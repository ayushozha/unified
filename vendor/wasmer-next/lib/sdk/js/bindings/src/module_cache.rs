use async_trait::async_trait;
use crossbeam_skiplist::SkipMap;
use wasmer::{Engine, Module};
use wasmer_module_cache::{CacheError, CacheKey, ModuleCache, ModuleHash};

/// The SDK transfers shared module handles with every worker task, so compiled
/// modules and their retained bytes can be cached once for the whole client.
/// The default JS thread-local cache duplicates Python in every worker. A
/// blocking map is also unsuitable here: lookups can run on the browser main
/// thread, where a contended mutex traps instead of waiting.
#[derive(Debug, Default)]
pub(crate) struct SharedModuleCache {
    modules: SkipMap<(ModuleHash, String), Module>,
}

impl SharedModuleCache {
    fn key(key: CacheKey, engine: &Engine) -> (ModuleHash, String) {
        (key.hash(), engine.deterministic_id().clone())
    }
}

#[async_trait]
impl ModuleCache for SharedModuleCache {
    async fn load(&self, key: CacheKey, engine: &Engine) -> Result<Option<Module>, CacheError> {
        let entry = self.modules.get(&Self::key(key, engine));
        Ok(entry.map(|entry| entry.value().clone()))
    }

    async fn contains(&self, key: CacheKey, engine: &Engine) -> Result<bool, CacheError> {
        Ok(self.modules.contains_key(&Self::key(key, engine)))
    }

    async fn save(
        &self,
        key: CacheKey,
        engine: &Engine,
        module: &Module,
    ) -> Result<(), CacheError> {
        self.modules.insert(Self::key(key, engine), module.clone());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use wasm_bindgen_test::wasm_bindgen_test;
    use wasmer::Engine;
    use wasmer_module_cache::{CacheKey, ModuleCache, ModuleHash};

    use super::SharedModuleCache;

    #[wasm_bindgen_test]
    async fn compiled_modules_are_shared_by_key_and_engine() {
        let wasm = b"\0asm\x01\0\0\0".to_vec();
        let key = CacheKey::from_hash(ModuleHash::new(&wasm));
        let engine = Engine::default();
        let cache = SharedModuleCache::default();
        assert!(!cache.contains(key, &engine).await.unwrap());
        assert!(cache.load(key, &engine).await.unwrap().is_none());
        let module = wasmer::Module::new(&engine, &wasm).unwrap();
        cache.save(key, &engine, &module).await.unwrap();
        assert!(cache.contains(key, &engine).await.unwrap());
        assert!(cache.load(key, &engine).await.unwrap().is_some());
    }
}
