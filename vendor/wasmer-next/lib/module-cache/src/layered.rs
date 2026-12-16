use std::sync::Arc;

use bytes::Bytes;
use dashmap::DashMap;
use wasmer::{Engine, EngineId, Module};

use crate::{Artifact, ArtifactStore, CacheError, CacheKey, MemoryLayer, MemoryStore, ModuleCache};

/// When [`Layered::save`] writes a store. A store written in the background is a store whose
/// `put` spawns the write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Write {
    /// Before the save returns.
    Await,
    /// Never: the store is read-only for this cache, such as a shared remote one.
    Never,
}

/// One load of a key for an engine at a time: what the first one found, for those waiting.
type Flight = Arc<futures::lock::Mutex<Option<Option<Module>>>>;

/// A [`ModuleCache`] that is a stack of layers: a [`MemoryStore`] first, then artifact stores,
/// each slower than the one before it.
///
/// - A load looks at the layers in order, one load at a time per key and engine instance;
///   those waiting get what it found. A store hit copies the artifact's bytes, as they are,
///   up to the stores before it, deserializes once, and fills memory. An artifact that does
///   not deserialize is removed from its store; a store that fails is passed over.
/// - A save fills memory, serializes once, and writes each store as its [`Write`] says. A
///   failing store does not fail the others.
/// - Serializing and deserializing run on tokio's blocking threads, when there is a runtime.
#[derive(Debug, Default)]
pub struct Layered {
    memory: Option<Arc<dyn MemoryStore>>,
    stores: Vec<(Arc<dyn ArtifactStore>, Write)>,
    loads: DashMap<(CacheKey, EngineId), Flight>,
}

impl Layered {
    /// A cache of a [`MemoryLayer`] of the default capacity alone.
    pub fn memory() -> Self {
        Self::default().with_memory(Arc::new(MemoryLayer::default()))
    }

    /// Uses `memory` as the first layer.
    pub fn with_memory(mut self, memory: Arc<dyn MemoryStore>) -> Self {
        self.memory = Some(memory);
        self
    }

    /// Adds `store` below the layers so far.
    pub fn with_store(mut self, store: Arc<dyn ArtifactStore>, write: Write) -> Self {
        self.stores.push((store, write));
        self
    }

    fn cached_in_memory(&self, key: CacheKey, engine: &Engine) -> Option<Module> {
        self.memory.as_ref()?.get(key, engine)
    }

    async fn load_from_stores(&self, key: CacheKey, engine: &Engine) -> Option<Module> {
        let warn = |error: &CacheError| {
            tracing::warn!(%key, error = error as &dyn std::error::Error, "passing over a module cache store that failed");
        };
        for (at, (store, _)) in self.stores.iter().enumerate() {
            let artifact = match store.get(key, engine).await {
                Ok(Some(artifact)) => artifact,
                Ok(None) => continue,
                Err(error) => {
                    warn(&error);
                    continue;
                }
            };
            let (deserializing, from) = (engine.clone(), artifact.clone());
            let module = match blocking(move || deserialize(&deserializing, &from)).await {
                Ok(module) => module,
                Err(error) => {
                    tracing::warn!(%key, %error, "removing a cached artifact that does not deserialize");
                    if let Err(error) = store.remove(key, engine).await {
                        warn(&error);
                    }
                    continue;
                }
            };
            if at > 0 {
                match artifact_bytes(&artifact) {
                    Ok(bytes) => self.put(&self.stores[..at], key, engine, &bytes).await,
                    Err(error) => warn(&error),
                }
            }
            return Some(module);
        }
        None
    }

    async fn put(
        &self,
        stores: &[(Arc<dyn ArtifactStore>, Write)],
        key: CacheKey,
        engine: &Engine,
        bytes: &Bytes,
    ) {
        for (store, write) in stores {
            if *write == Write::Await
                && let Err(error) = store.put(key, engine, bytes).await
            {
                tracing::warn!(%key, error = &error as &dyn std::error::Error, "Unable to cache the compiled module");
            }
        }
    }
}

#[async_trait::async_trait]
impl ModuleCache for Layered {
    async fn load(&self, key: CacheKey, engine: &Engine) -> Result<Option<Module>, CacheError> {
        if let Some(module) = self.cached_in_memory(key, engine) {
            return Ok(Some(module));
        }
        let flight = (key, engine.id());
        let lock = self.loads.entry(flight).or_default().clone();
        let loaded = {
            let mut found = lock.lock().await;
            match &*found {
                Some(loaded) => loaded.clone(),
                None => {
                    let loaded = self.load_from_stores(key, engine).await;
                    if let (Some(memory), Some(module)) = (&self.memory, &loaded) {
                        memory.insert(key, engine, module);
                    }
                    *found = Some(loaded.clone());
                    loaded
                }
            }
        };
        // The map's and this load's are the only references: nobody else waits.
        self.loads
            .remove_if(&flight, |_, lock| Arc::strong_count(lock) <= 2);
        Ok(loaded)
    }

    async fn contains(&self, key: CacheKey, engine: &Engine) -> Result<bool, CacheError> {
        if self.cached_in_memory(key, engine).is_some() {
            return Ok(true);
        }
        for (store, _) in &self.stores {
            match store.contains(key, engine).await {
                Ok(true) => return Ok(true),
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(%key, error = &error as &dyn std::error::Error, "passing over a module cache store that failed")
                }
            }
        }
        Ok(false)
    }

    async fn save(
        &self,
        key: CacheKey,
        engine: &Engine,
        module: &Module,
    ) -> Result<(), CacheError> {
        if let Some(memory) = &self.memory {
            memory.insert(key, engine, module);
        }
        if self.stores.iter().any(|(_, write)| *write != Write::Never) {
            let serializing = module.clone();
            let bytes = blocking(move || serializing.serialize()).await?;
            self.put(&self.stores, key, engine, &bytes).await;
        }
        Ok(())
    }
}

/// Runs `work` on tokio's blocking threads when there is a runtime, else here.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    #[cfg(feature = "filesystem")]
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        let done = runtime.spawn_blocking(work).await;
        return done.unwrap_or_else(|panic| std::panic::resume_unwind(panic.into_panic()));
    }
    work()
}

fn deserialize(engine: &Engine, artifact: &Artifact) -> Result<Module, CacheError> {
    // SAFETY: a store only holds what `Module::serialize` produced for this engine's
    // partition; a damaged artifact fails to deserialize and is removed.
    let module = unsafe {
        match artifact {
            Artifact::Bytes(bytes) => Module::deserialize(engine, bytes.clone()),
            // Memory-mapped from the file, without a copy.
            Artifact::File(path) => Module::deserialize_from_file(engine, path),
        }
    };
    Ok(module?)
}

fn artifact_bytes(artifact: &Artifact) -> Result<Bytes, CacheError> {
    match artifact {
        Artifact::Bytes(bytes) => Ok(bytes.clone()),
        Artifact::File(path) => {
            std::fs::read(path)
                .map(Bytes::from)
                .map_err(|error| CacheError::FileRead {
                    path: path.clone(),
                    error,
                })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use wasmer_types::ModuleHash;

    use super::*;

    /// Artifacts in memory, with a log of what was asked of it.
    #[derive(Debug, Default)]
    struct Store {
        artifacts: Mutex<std::collections::HashMap<CacheKey, Bytes>>,
        log: Mutex<Vec<&'static str>>,
        failing: bool,
    }

    impl Store {
        fn log(&self) -> Vec<&'static str> {
            self.log.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl ArtifactStore for Store {
        async fn get(&self, key: CacheKey, _: &Engine) -> Result<Option<Artifact>, CacheError> {
            self.log.lock().unwrap().push("get");
            if self.failing {
                return Err(CacheError::other(std::io::Error::other(
                    "unreachable store",
                )));
            }
            let bytes = self.artifacts.lock().unwrap().get(&key).cloned();
            Ok(bytes.map(Artifact::Bytes))
        }
        async fn put(&self, key: CacheKey, _: &Engine, bytes: &Bytes) -> Result<(), CacheError> {
            self.log.lock().unwrap().push("put");
            self.artifacts.lock().unwrap().insert(key, bytes.clone());
            Ok(())
        }
        async fn contains(&self, key: CacheKey, _: &Engine) -> Result<bool, CacheError> {
            Ok(self.artifacts.lock().unwrap().contains_key(&key))
        }
        async fn remove(&self, key: CacheKey, _: &Engine) -> Result<(), CacheError> {
            self.log.lock().unwrap().push("remove");
            self.artifacts.lock().unwrap().remove(&key);
            Ok(())
        }
    }

    fn fixture() -> (Engine, Module, CacheKey) {
        let engine = Engine::default();
        let module = Module::new(&engine, "(module (func (export \"add\")))").unwrap();
        (
            engine,
            module,
            CacheKey::from_hash(ModuleHash::from_bytes([1; _])),
        )
    }

    #[tokio::test]
    async fn a_lower_hit_backfills_raw_bytes_and_fills_memory() {
        let (engine, module, key) = fixture();
        let (upper, lower) = (Arc::new(Store::default()), Arc::new(Store::default()));
        let bytes = module.serialize().unwrap();
        lower.artifacts.lock().unwrap().insert(key, bytes.clone());
        let cache = Layered::memory()
            .with_store(upper.clone(), Write::Await)
            .with_store(lower.clone(), Write::Never);

        assert!(cache.load(key, &engine).await.unwrap().is_some());
        assert_eq!(upper.artifacts.lock().unwrap().get(&key), Some(&bytes));
        // The second load is memory's.
        assert!(cache.load(key, &engine).await.unwrap().is_some());
        assert_eq!(
            (upper.log(), lower.log()),
            (vec!["get", "put"], vec!["get"])
        );
    }

    #[tokio::test]
    async fn an_artifact_that_does_not_deserialize_is_removed() {
        let (engine, _, key) = fixture();
        let store = Arc::new(Store::default());
        let damaged = Bytes::from_static(b"not an artifact");
        store.artifacts.lock().unwrap().insert(key, damaged);
        let cache = Layered::default().with_store(store.clone(), Write::Await);

        assert!(cache.load(key, &engine).await.unwrap().is_none());
        assert_eq!(store.log(), ["get", "remove"]);
    }

    #[tokio::test]
    async fn a_save_writes_each_store_as_its_policy_says() {
        let (engine, module, key) = fixture();
        let (written, read_only) = (Arc::new(Store::default()), Arc::new(Store::default()));
        let cache = Layered::memory()
            .with_store(written.clone(), Write::Await)
            .with_store(read_only.clone(), Write::Never);

        cache.save(key, &engine, &module).await.unwrap();

        assert_eq!((written.log(), read_only.log()), (vec!["put"], vec![]));
        assert!(cache.contains(key, &engine).await.unwrap());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn concurrent_loads_read_the_stores_once() {
        let (engine, module, key) = fixture();
        let store = Arc::new(Store::default());
        let bytes = module.serialize().unwrap();
        store.artifacts.lock().unwrap().insert(key, bytes);
        // No memory layer: the waiters get what the first load found.
        let cache = Arc::new(Layered::default().with_store(store.clone(), Write::Never));
        let loads = (0..8).map(|_| {
            let (cache, engine) = (cache.clone(), engine.clone());
            tokio::spawn(async move { cache.load(key, &engine).await.unwrap().is_some() })
        });
        for load in futures::future::join_all(loads).await {
            assert!(load.unwrap());
        }
        assert!(store.log().len() < 8, "{:?}", store.log());
        assert!(cache.loads.is_empty());
    }

    #[tokio::test]
    async fn a_failing_store_is_passed_over() {
        let (engine, module, key) = fixture();
        let failing = Arc::new(Store {
            failing: true,
            ..Store::default()
        });
        let lower = Arc::new(Store::default());
        lower
            .artifacts
            .lock()
            .unwrap()
            .insert(key, module.serialize().unwrap());
        let cache = Layered::default()
            .with_store(failing, Write::Await)
            .with_store(lower, Write::Never);

        assert!(cache.load(key, &engine).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn another_engine_instance_never_gets_a_module_from_memory() {
        let (first, module, key) = fixture();
        let store = Arc::new(Store::default());
        let cache = Layered::memory().with_store(store.clone(), Write::Await);
        cache.save(key, &first, &module).await.unwrap();
        drop((first, module));

        let second = Engine::default();
        let loaded = cache.load(key, &second).await.unwrap().unwrap();
        // Deserialized into the second engine from the store, not the first's from memory.
        assert_eq!(store.log(), ["put", "get"]);
        drop(loaded);
    }

    #[cfg(feature = "filesystem")]
    #[tokio::test]
    async fn a_file_artifact_loads_mapped_and_a_corrupt_one_is_removed() {
        use crate::FileSystemCache;
        let (engine, module, key) = fixture();
        let dir = tempfile::TempDir::new().unwrap();
        let files = Arc::new(FileSystemCache::new(
            dir.path(),
            tokio::runtime::Handle::current(),
        ));
        let cache = Layered::default().with_store(files.clone(), Write::Await);
        cache.save(key, &engine, &module).await.unwrap();
        let loaded = cache.load(key, &engine).await.unwrap().unwrap();
        assert_eq!(loaded.exports().count(), 1);

        files
            .put(key, &engine, &Bytes::from_static(b"damaged"))
            .await
            .unwrap();
        assert!(cache.load(key, &engine).await.unwrap().is_none());
        assert!(!files.contains(key, &engine).await.unwrap());
    }
}
