use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

use futures::executor::block_on;
use wasmer_module_cache::Layered;

use super::*;

/// [`WasixCompiler`], counting its compiles.
#[derive(Default)]
struct Counting(AtomicUsize, WasixCompiler);

impl Compiler for Counting {
    fn version(&self) -> Cow<'_, str> {
        WasixCompiler::version().into()
    }

    fn compile<'a>(
        &'a self,
        request: CompileRequest<'a>,
    ) -> LocalBoxFuture<'a, Result<Compiled, LoadError>> {
        self.0.fetch_add(1, Ordering::Relaxed);
        self.1.compile(request)
    }
}

fn loader() -> (ModuleLoader, Arc<Counting>) {
    let compiler = Arc::new(Counting::default());
    let cache = Arc::new(Layered::memory());
    (
        ModuleLoader::new(cache, Arc::new(HintEngine), compiler.clone()),
        compiler,
    )
}

fn main_image() -> Image {
    let wasm = wat::parse_str(r#"(module (import "wasixv2" "unused" (func)))"#).unwrap();
    Image::copied(wasm)
}

#[test]
fn a_main_image_compiles_once_as_it_is_and_comes_back_with_its_module() {
    let (loader, compiler) = loader();
    let engine = Engine::default();
    for image in [main_image(), main_image()] {
        let (_, module) = block_on(loader.load_request(&engine, Request::main(&image))).unwrap();
        #[cfg(feature = "sys")]
        assert_eq!(module.info().hash, Some(ModuleHash::new(image.bytes())));
        #[cfg(not(feature = "sys"))]
        let _ = module;
    }
    assert_eq!(compiler.0.load(Ordering::Relaxed), 1);
}

#[test]
fn a_dynamically_linked_main_compiles_from_its_own_bytes() {
    let (loader, _) = loader();
    // A start function, and a `dylink.0` section with an empty memory-info.
    let mut wasm =
        wat::parse_str(r#"(module (import "wasixv2" "unused" (func)) (func $init) (start $init))"#)
            .unwrap();
    wasm.extend_from_slice(b"\0\x0f\x08dylink.0\x01\x04\0\0\0\0");
    let image = Image::copied(wasm);
    let (_, module) =
        block_on(loader.load_request(&Engine::default(), Request::main(&image))).unwrap();
    assert_eq!(module.custom_sections("dylink.0").count(), 1);
    #[cfg(feature = "sys")]
    {
        let info = module.info();
        assert_eq!(info.hash, Some(ModuleHash::new(image.bytes())));
        assert!(info.start_function.is_some(), "its start function is kept");
    }
}

#[test]
fn the_observer_sees_every_load_start_and_finish_under_its_key() {
    let (loader, _) = loader();
    let events = Arc::new(Mutex::new(Vec::new()));
    let record = events.clone();
    let loader = loader.with_observer(Arc::new(move |key, event| {
        record.lock().unwrap().push((key, event));
    }));
    let engine = Engine::default();
    let image = main_image();
    for _ in 0..2 {
        block_on(loader.load_request(&engine, Request::main(&image))).unwrap();
    }
    let key = loader.key(&engine, &Request::main(&image));
    let (started, finished) = ((key, LoadEvent::Started), (key, LoadEvent::Finished));
    assert_eq!(
        *events.lock().unwrap(),
        [started, finished, started, finished]
    );
}

#[test]
fn a_side_module_compiles_once_per_layout() {
    let (loader, compiler) = loader();
    let engine = Engine::default();
    let source = wat::parse_str("(module)").unwrap();
    let side = |layout: &str| Request::side(ContentHash::of(b"side"), layout.into(), &source);
    for layout in ["a", "a", "b"] {
        block_on(loader.load_on(&engine, side(layout))).unwrap();
    }
    assert_eq!(compiler.0.load(Ordering::Relaxed), 2);
}

#[test]
fn a_recorded_hash_is_trusted_and_keys_apart_from_the_computed_one() {
    let (loader, _) = loader();
    let engine = Engine::default();
    let recorded = main_image().with_content_hash(ContentHash::cell(Some([7; 32])));
    let computed = main_image();
    let key = |image| loader.key(&engine, &Request::main(image));
    assert_ne!(key(&recorded), key(&computed));
    assert_eq!(recorded.content_hash().as_bytes(), &[7; 32]);
}

/// Artifacts in memory, by key and engine kind, as a store shared by several loaders is.
#[derive(Debug, Default)]
struct Artifacts(Mutex<std::collections::HashMap<(CacheKey, String), bytes::Bytes>>);

#[async_trait::async_trait]
impl wasmer_module_cache::ArtifactStore for Artifacts {
    async fn get(
        &self,
        key: CacheKey,
        engine: &Engine,
    ) -> Result<Option<wasmer_module_cache::Artifact>, CacheError> {
        let bytes = self
            .0
            .lock()
            .unwrap()
            .get(&(key, engine.deterministic_id()))
            .cloned();
        Ok(bytes.map(wasmer_module_cache::Artifact::Bytes))
    }
    async fn put(
        &self,
        key: CacheKey,
        engine: &Engine,
        bytes: &bytes::Bytes,
    ) -> Result<(), CacheError> {
        let entry = (key, engine.deterministic_id());
        self.0.lock().unwrap().insert(entry, bytes.clone());
        Ok(())
    }
    async fn contains(&self, key: CacheKey, engine: &Engine) -> Result<bool, CacheError> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .contains_key(&(key, engine.deterministic_id())))
    }
    async fn remove(&self, key: CacheKey, engine: &Engine) -> Result<(), CacheError> {
        self.0
            .lock()
            .unwrap()
            .remove(&(key, engine.deterministic_id()));
        Ok(())
    }
}

use wasmer_module_cache::CacheError;

#[test]
fn a_second_loader_over_the_same_store_compiles_no_side_module() {
    let store = Arc::new(Artifacts::default());
    let source = wat::parse_str("(module)").unwrap();
    let side = || Request::side(ContentHash::of(b"side"), "tls".into(), &source);
    let mut compiles = Vec::new();
    for _ in 0..2 {
        let compiler = Arc::new(Counting::default());
        let cache = Layered::memory().with_store(store.clone(), wasmer_module_cache::Write::Await);
        let loader = ModuleLoader::new(Arc::new(cache), Arc::new(HintEngine), compiler.clone());
        block_on(loader.load_on(&Engine::default(), side())).unwrap();
        compiles.push(compiler.0.load(Ordering::Relaxed));
    }
    assert_eq!(compiles, [1, 0]);
}

#[test]
fn the_check_runs_on_hits_too() {
    let (loader, _) = loader();
    let checked = Arc::new(AtomicUsize::new(0));
    let loader = loader.with_check(Arc::new({
        let checked = checked.clone();
        move |_: &Module| {
            checked.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
    }));
    let engine = Engine::default();
    for _ in 0..2 {
        block_on(loader.load_request(&engine, Request::main(&main_image()))).unwrap();
    }
    assert_eq!(checked.load(Ordering::Relaxed), 2);
}

/// A cache that cannot be read or written.
#[derive(Debug)]
struct Broken;

#[async_trait::async_trait]
impl ModuleCache for Broken {
    async fn load(&self, _: CacheKey, _: &Engine) -> Result<Option<Module>, CacheError> {
        Err(CacheError::other(std::io::Error::other("broken")))
    }
    async fn contains(&self, _: CacheKey, _: &Engine) -> Result<bool, CacheError> {
        Err(CacheError::other(std::io::Error::other("broken")))
    }
    async fn save(&self, _: CacheKey, _: &Engine, _: &Module) -> Result<(), CacheError> {
        Err(CacheError::other(std::io::Error::other("broken")))
    }
}

#[test]
fn a_cache_that_fails_is_a_miss() {
    let compiler = Arc::new(Counting::default());
    let loader = ModuleLoader::new(Arc::new(Broken), Arc::new(HintEngine), compiler.clone());
    block_on(loader.load_request(&Engine::default(), Request::main(&main_image()))).unwrap();
    assert_eq!(compiler.0.load(Ordering::Relaxed), 1);
}

/// [`WasixCompiler`] with another version, as a change to preparation bumps it.
struct Bumped(WasixCompiler);

impl Compiler for Bumped {
    fn version(&self) -> Cow<'_, str> {
        format!("{}-bumped", WasixCompiler::version()).into()
    }
    fn compile<'a>(
        &'a self,
        request: CompileRequest<'a>,
    ) -> LocalBoxFuture<'a, Result<Compiled, LoadError>> {
        self.0.compile(request)
    }
}

#[test]
fn the_key_changes_with_the_compiler_version() {
    let (loader, _) = loader();
    let cache = Arc::new(Layered::memory());
    let bumped = ModuleLoader::new(
        cache,
        Arc::new(HintEngine),
        Arc::new(Bumped(Default::default())),
    );
    let (engine, image) = (Engine::default(), main_image());
    assert_ne!(
        loader.key(&engine, &Request::main(&image)),
        bumped.key(&engine, &Request::main(&image))
    );
}

#[test]
fn concurrent_compiles_share_a_module_per_engine_instance_only() {
    let compiles = Arc::new(AtomicUsize::new(0));
    let module_new: ModuleNew = Arc::new({
        let compiles = compiles.clone();
        move |engine, input, _| {
            compiles.fetch_add(1, Ordering::Relaxed);
            // Long enough for every load to be in flight at once.
            std::thread::sleep(std::time::Duration::from_millis(200));
            Module::new(engine, input)
        }
    });
    let compiler = Arc::new(WasixCompiler::default().with_module_new(module_new));
    let saves = Arc::new(AtomicUsize::new(0));
    let cache = Arc::new(CountingSaves(Layered::default(), saves.clone()));
    let loader = Arc::new(ModuleLoader::new(cache, Arc::new(HintEngine), compiler));
    let (first, second) = (Engine::default(), Engine::default());
    let barrier = Arc::new(std::sync::Barrier::new(4));
    let loads: Vec<_> = [&first, &first, &second, &second]
        .into_iter()
        .map(|engine| {
            let (loader, engine, barrier) = (loader.clone(), engine.clone(), barrier.clone());
            std::thread::spawn(move || {
                barrier.wait();
                let request = Request::raw(b"\0asm\x01\0\0\0");
                block_on(loader.load_on(&engine, request)).unwrap();
            })
        })
        .collect();
    for load in loads {
        load.join().unwrap();
    }
    // One compile, and one save, per engine instance: the waiters on each took its module.
    assert_eq!(compiles.load(Ordering::Relaxed), 2);
    assert_eq!(saves.load(Ordering::Relaxed), 2);
}

/// A cache counting its saves.
#[derive(Debug)]
struct CountingSaves(Layered, Arc<AtomicUsize>);

#[async_trait::async_trait]
impl ModuleCache for CountingSaves {
    async fn load(&self, key: CacheKey, engine: &Engine) -> Result<Option<Module>, CacheError> {
        self.0.load(key, engine).await
    }
    async fn contains(&self, key: CacheKey, engine: &Engine) -> Result<bool, CacheError> {
        self.0.contains(key, engine).await
    }
    async fn save(
        &self,
        key: CacheKey,
        engine: &Engine,
        module: &Module,
    ) -> Result<(), CacheError> {
        self.1.fetch_add(1, Ordering::Relaxed);
        self.0.save(key, engine, module).await
    }
}
