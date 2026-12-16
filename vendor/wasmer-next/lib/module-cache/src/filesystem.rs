use std::path::{Path, PathBuf};

use bytes::Bytes;
use tempfile::NamedTempFile;
use tokio::io::AsyncWriteExt;
use wasmer::Engine;

use crate::{Artifact, ArtifactStore, CacheError, CacheKey};
use tokio::runtime::Handle;

/// An [`ArtifactStore`] in a folder on the host filesystem, one file per artifact, which
/// loads memory-mapped.
#[derive(Debug, Clone)]
pub struct FileSystemCache {
    cache_dir: PathBuf,
    handle: Handle,
}

impl FileSystemCache {
    /// Use the supplied Tokio runtime for filesystem and serialization work.
    /// The caller must keep that runtime alive while using this cache.
    pub fn new(cache_dir: impl Into<PathBuf>, handle: Handle) -> Self {
        Self {
            cache_dir: cache_dir.into(),
            handle,
        }
    }

    /// Directory containing the versioned compiled-artifact caches.
    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    fn path(&self, key: CacheKey, deterministic_id: &str) -> PathBuf {
        let artifact_version = wasmer_types::ARTIFACT_VERSION;
        self.cache_dir
            .join(format!("{deterministic_id}-v{artifact_version}"))
            .join(key.to_string())
            .with_extension("bin")
    }
}

/// Saves `bytes` to `path`, through a temporary file so concurrent readers never see a
/// partial artifact. A tokio reactor must be available.
#[tracing::instrument(target = "wasmer_wasix::runtime::module_cache::filesystem", level = "debug", skip_all, fields(? path))]
async fn tokio_save(path: PathBuf, bytes: Bytes) -> Result<(), CacheError> {
    let parent = path
        .parent()
        .expect("Unreachable - always created by joining onto cache_dir");

    if let Err(e) = tokio::fs::create_dir_all(parent).await {
        tracing::event!(target: "wasmer_wasix::runtime::module_cache::filesystem", tracing::Level::WARN,
            dir=%parent.display(),
            error=&e as &dyn std::error::Error,
            "Unable to create the cache directory",
        );
    }

    // TODO: NamedTempFile is blocking and we should use the appropriate tokio function instead.
    let (file, temp) = NamedTempFile::new_in(parent)
        .map_err(CacheError::other)?
        .into_parts();
    let mut file = tokio::fs::File::from_std(file);
    let mut writer = tokio::io::BufWriter::new(&mut file);
    if let Err(error) = writer.write_all(&bytes).await {
        return Err(CacheError::FileWrite { path, error });
    }
    if let Err(error) = writer.flush().await {
        return Err(CacheError::FileWrite { path, error });
    }

    temp.persist(&path).map_err(CacheError::other)?;
    tracing::event!(target: "wasmer_wasix::runtime::module_cache::filesystem", tracing::Level::DEBUG, path=%path.display(), "Saved to disk");

    Ok(())
}

fn file_read(path: &Path) -> impl FnOnce(std::io::Error) -> CacheError + '_ {
    move |error| CacheError::FileRead {
        path: path.to_path_buf(),
        error,
    }
}

// Tokio work runs on the bundled runtime, not the caller's: callers may poll with any executor.
#[async_trait::async_trait]
impl ArtifactStore for FileSystemCache {
    async fn get(&self, key: CacheKey, engine: &Engine) -> Result<Option<Artifact>, CacheError> {
        if !self.contains(key, engine).await? {
            return Ok(None);
        }
        let path = self.path(key, &engine.deterministic_id());
        tracing::event!(target: "wasmer_wasix::runtime::module_cache::filesystem", tracing::Level::DEBUG, path=%path.display(), "Cache hit!");
        Ok(Some(Artifact::File(path)))
    }

    async fn put(&self, key: CacheKey, engine: &Engine, bytes: &Bytes) -> Result<(), CacheError> {
        let path = self.path(key, &engine.deterministic_id());
        let bytes = bytes.clone();
        self.handle.spawn(tokio_save(path, bytes)).await.unwrap()
    }

    async fn contains(&self, key: CacheKey, engine: &Engine) -> Result<bool, CacheError> {
        let path = self.path(key, &engine.deterministic_id());
        let exists = self.handle.spawn(async move {
            let exists = tokio::fs::try_exists(&path).await;
            exists.map_err(file_read(&path))
        });
        exists.await.unwrap()
    }

    async fn remove(&self, key: CacheKey, engine: &Engine) -> Result<(), CacheError> {
        let path = self.path(key, &engine.deterministic_id());
        let removed = self.handle.spawn(async move {
            match tokio::fs::remove_file(&path).await {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    Err(file_read(&path)(error))
                }
                _ => Ok(()),
            }
        });
        removed.await.unwrap()
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;
    use tokio::runtime::Handle;
    use wasmer_types::ModuleHash;

    use super::*;

    fn store(dir: &Path) -> (FileSystemCache, CacheKey, Engine) {
        let key = CacheKey::from_hash(ModuleHash::from_bytes([1; _]));
        (
            FileSystemCache::new(dir, Handle::current()),
            key,
            Engine::default(),
        )
    }

    #[tokio::test]
    async fn put_creates_the_cache_dir_and_get_finds_the_file() {
        let temp = TempDir::new().unwrap();
        let cache_dir = temp.path().join("this").join("doesn't").join("exist");
        let (cache, key, engine) = store(&cache_dir);
        assert!(cache.get(key, &engine).await.unwrap().is_none());

        cache
            .put(key, &engine, &Bytes::from_static(b"artifact"))
            .await
            .unwrap();

        let Some(Artifact::File(path)) = cache.get(key, &engine).await.unwrap() else {
            panic!("no artifact file");
        };
        assert_eq!(path, cache.path(key, &engine.deterministic_id()));
        assert_eq!(std::fs::read(path).unwrap(), b"artifact");
    }

    #[tokio::test]
    async fn remove_deletes_the_artifact_and_tolerates_a_missing_one() {
        let temp = TempDir::new().unwrap();
        let (cache, key, engine) = store(temp.path());
        cache
            .put(key, &engine, &Bytes::from_static(b"artifact"))
            .await
            .unwrap();

        cache.remove(key, &engine).await.unwrap();
        cache.remove(key, &engine).await.unwrap();

        assert!(!cache.contains(key, &engine).await.unwrap());
    }

    #[tokio::test]
    async fn replacing_an_artifact_preserves_an_open_reader() {
        use std::io::Read as _;
        let temp = TempDir::new().unwrap();
        let (cache, key, engine) = store(temp.path());
        cache
            .put(key, &engine, &Bytes::from_static(b"original"))
            .await
            .unwrap();
        let path = cache.path(key, &engine.deterministic_id());
        let mut reader = std::fs::File::open(&path).unwrap();

        cache
            .put(key, &engine, &Bytes::from_static(b"replacement"))
            .await
            .unwrap();

        let mut old = Vec::new();
        reader.read_to_end(&mut old).unwrap();
        assert_eq!(
            old, b"original",
            "replacement changed the bytes an open reader sees"
        );
        assert_eq!(std::fs::read(path).unwrap(), b"replacement");
    }
}
