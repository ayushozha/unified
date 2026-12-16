use std::{fmt, fmt::Debug, ops::Deref, path::PathBuf};

use bytes::Bytes;
use wasmer::{Engine, Module};
use wasmer_types::ModuleHash;

/// What a cache stores a compiled module under, alongside its engine's
/// [`Engine::deterministic_id()`]. Built by a key builder (`wasix-load` composes every key
/// from what the module is compiled from and how); caches treat it as opaque.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CacheKey(ModuleHash);

impl CacheKey {
    /// The key whose hash is `hash`.
    pub fn from_hash(hash: ModuleHash) -> Self {
        Self(hash)
    }

    /// The key's hash.
    pub fn hash(&self) -> ModuleHash {
        self.0
    }
}

impl fmt::Display for CacheKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

/// A cache of compiled WebAssembly modules, partitioned by engine. One cache can be a stack of
/// layers ([`crate::Layered`]); the loader only sees this trait.
///
/// Implementations can assume that a key always names the "same" module and that
/// [`ModuleCache::load()`] is called far more often than [`ModuleCache::save()`].
#[async_trait::async_trait]
pub trait ModuleCache: Debug + Send + Sync {
    /// The module stored under `key` for `engine`, if any.
    async fn load(&self, key: CacheKey, engine: &Engine) -> Result<Option<Module>, CacheError>;

    /// Whether a module is stored under `key` for `engine`.
    async fn contains(&self, key: CacheKey, engine: &Engine) -> Result<bool, CacheError>;

    /// Stores `module`, compiled by `engine`, under `key`.
    async fn save(&self, key: CacheKey, engine: &Engine, module: &Module)
    -> Result<(), CacheError>;
}

#[async_trait::async_trait]
impl<D, C> ModuleCache for D
where
    D: Deref<Target = C> + Debug + Send + Sync,
    C: ModuleCache + ?Sized,
{
    async fn load(&self, key: CacheKey, engine: &Engine) -> Result<Option<Module>, CacheError> {
        (**self).load(key, engine).await
    }

    async fn contains(&self, key: CacheKey, engine: &Engine) -> Result<bool, CacheError> {
        (**self).contains(key, engine).await
    }

    async fn save(
        &self,
        key: CacheKey,
        engine: &Engine,
        module: &Module,
    ) -> Result<(), CacheError> {
        (**self).save(key, engine, module).await
    }
}

/// A serialized module as a store holds it.
#[derive(Debug, Clone)]
pub enum Artifact {
    /// The artifact's bytes.
    Bytes(Bytes),
    /// A local file holding them, which deserializes without a copy (memory-mapped).
    File(PathBuf),
}

/// A layer that keeps serialized modules: a directory, an object store, ...
#[async_trait::async_trait]
pub trait ArtifactStore: Debug + Send + Sync {
    /// The artifact stored under `key` for `engine`, if any.
    async fn get(&self, key: CacheKey, engine: &Engine) -> Result<Option<Artifact>, CacheError>;

    /// Stores `bytes`, a module `engine` serialized, under `key`.
    async fn put(&self, key: CacheKey, engine: &Engine, bytes: &Bytes) -> Result<(), CacheError>;

    /// Whether an artifact is stored under `key` for `engine`.
    async fn contains(&self, key: CacheKey, engine: &Engine) -> Result<bool, CacheError>;

    /// Removes the artifact under `key` for `engine`, such as one that does not deserialize.
    async fn remove(&self, key: CacheKey, engine: &Engine) -> Result<(), CacheError>;
}

/// Possible errors that may occur during [`ModuleCache`] operations.
#[derive(Debug, thiserror::Error)]
pub enum CacheError {
    /// The module could not be serialized.
    #[error("Unable to serialize the module")]
    Serialize(#[from] wasmer::SerializeError),
    /// The module artifact could not be deserialized.
    #[error("Unable to deserialize the module")]
    Deserialize(#[from] wasmer::DeserializeError),
    /// The cache file could not be read.
    #[error("Unable to read from \"{}\"", path.display())]
    FileRead {
        /// Cache artifact path.
        path: PathBuf,
        /// Original filesystem failure.
        #[source]
        error: std::io::Error,
    },
    /// The cache file could not be written.
    #[error("Unable to write to \"{}\"", path.display())]
    FileWrite {
        /// Cache artifact path.
        path: PathBuf,
        /// Original filesystem failure.
        #[source]
        error: std::io::Error,
    },
    /// A catch-all variant for any other errors that may occur.
    #[error(transparent)]
    Other(Box<dyn std::error::Error + Send + Sync>),
}

impl CacheError {
    /// Preserve a custom cache failure.
    pub fn other(error: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self::Other(Box::new(error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_object_safe() {
        let _: Option<Box<dyn ModuleCache>> = None;
        let _: Option<Box<dyn ArtifactStore>> = None;
    }

    #[test]
    fn key_is_displayed_as_hex() {
        let key = CacheKey::from_hash(ModuleHash::from_bytes(std::array::from_fn(|i| i as u8)));
        assert_eq!(
            key.to_string(),
            "000102030405060708090A0B0C0D0E0F101112131415161718191A1B1C1D1E1F"
        );
    }
}
