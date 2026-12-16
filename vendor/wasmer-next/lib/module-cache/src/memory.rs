use std::sync::atomic::{AtomicU64, Ordering};

use dashmap::DashMap;
use wasmer::{Engine, EngineId, Module};

use crate::CacheKey;

/// Compiled modules in memory: the first layer of a [`crate::Layered`] cache.
///
/// Entries are per engine *instance* ([`Engine::id`]), never per engine kind: a module's code
/// lives in the engine that compiled or deserialized it, and another engine of the same kind
/// must not run it.
pub trait MemoryStore: std::fmt::Debug + Send + Sync {
    /// The module under `key` for `engine`, if any.
    fn get(&self, key: CacheKey, engine: &Engine) -> Option<Module>;

    /// Keeps `module`, compiled by `engine`, under `key`.
    fn insert(&self, key: CacheKey, engine: &Engine, module: &Module);
}

/// A [`MemoryStore`] holding at most a given number of modules, evicting the oldest.
#[derive(Debug)]
pub struct MemoryLayer {
    modules: DashMap<(CacheKey, EngineId), (Module, u64)>,
    capacity: usize,
    inserted: AtomicU64,
}

impl MemoryLayer {
    /// How many modules [`MemoryLayer::default`] keeps.
    pub const DEFAULT_CAPACITY: usize = 256;

    /// An empty layer for at most `capacity` modules.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            modules: DashMap::new(),
            capacity,
            inserted: AtomicU64::new(0),
        }
    }
}

impl Default for MemoryLayer {
    fn default() -> Self {
        Self::with_capacity(Self::DEFAULT_CAPACITY)
    }
}

impl MemoryStore for MemoryLayer {
    fn get(&self, key: CacheKey, engine: &Engine) -> Option<Module> {
        let module = self.modules.get(&(key, engine.id()))?;
        tracing::event!(target: "wasmer_module_cache::memory", tracing::Level::DEBUG, %key, "Cache hit!");
        Some(module.value().0.clone())
    }

    fn insert(&self, key: CacheKey, engine: &Engine, module: &Module) {
        let order = self.inserted.fetch_add(1, Ordering::Relaxed);
        self.modules
            .insert((key, engine.id()), (module.clone(), order));
        while self.modules.len() > self.capacity {
            let oldest = self.modules.iter().min_by_key(|entry| entry.value().1);
            let Some(oldest) = oldest.map(|entry| *entry.key()) else {
                break;
            };
            self.modules.remove(&oldest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasmer_types::ModuleHash;

    fn module(engine: &Engine) -> Module {
        Module::new(engine, "(module (func (export \"add\")))").unwrap()
    }

    fn key(byte: u8) -> CacheKey {
        CacheKey::from_hash(ModuleHash::from_bytes([byte; _]))
    }

    #[test]
    fn a_module_is_found_for_its_engine_instance_only() {
        let (first, second) = (Engine::default(), Engine::default());
        assert_eq!(first.deterministic_id(), second.deterministic_id());
        let layer = MemoryLayer::default();
        layer.insert(key(1), &first, &module(&first));

        assert!(layer.get(key(1), &first.clone()).is_some());
        drop(first);
        assert!(layer.get(key(1), &second).is_none());
    }

    #[test]
    fn the_oldest_module_goes_past_the_capacity() {
        let engine = Engine::default();
        let layer = MemoryLayer::with_capacity(2);
        for byte in 1..=3 {
            layer.insert(key(byte), &engine, &module(&engine));
        }
        assert!(layer.get(key(1), &engine).is_none());
        assert!(layer.get(key(2), &engine).is_some() && layer.get(key(3), &engine).is_some());
    }
}
