//! Compiled modules retain their allocating feature engines through one owner, and every
//! module a run loads goes through one [`ModuleLoader`] over the client's module cache.
use crate::client::ClientInner;
use crate::runtime::{ModuleObserver, ModulePhase, ModuleValidator, Runtime};
use futures::future::LocalBoxFuture;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Weak;
use std::{
    borrow::Cow,
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use wasix_load::{
    CacheKey, ContentHash, EngineSelect, LoadEvent, ModuleLoader, ModuleNew, Request, SelectCx,
    WasixCompiler,
};
use wasix_runtime::{Image, LoadError, Loader, LocalFuture, SideRequest};
use wasmer::{Engine, Module};
use wasmer_extension::EngineChange;
use wasmer_module_cache::ModuleCache;
use wasmer_types::Features;
#[cfg(not(target_arch = "wasm32"))]
use wasmer_types::ModuleHash;

type MakeEngine = Box<dyn Fn(&Features) -> anyhow::Result<Engine> + Send + Sync>;

/// The engines of a client, or of one command whose extensions change them: one per set of
/// WebAssembly features, the [`EngineSelect`] of its loaders. The sys artifact contains code
/// pointers into its allocating Engine, so the module cache over these engines is dropped
/// before them.
pub(crate) struct CompilationOwner {
    engines: Mutex<Vec<(Features, Engine)>>,
    make_engine: MakeEngine,
    /// What changes the code the engines compile but they do not tell ([`EngineSelect::fingerprint`]).
    fingerprint: String,
    /// The features packages record for their modules, by the module's hash: they pick a
    /// recorded module's engine.
    recorded: Mutex<HashMap<ContentHash, Features>>,
    /// A changed engine profile gets its own slot, just like its compiled modules.
    #[cfg(feature = "sys")]
    table_analysis: wasix_runtime::TableAnalysisCache,
}
impl CompilationOwner {
    /// Engines come from the client's runtime.
    pub(crate) fn new(runtime: Arc<dyn Runtime>) -> Arc<Self> {
        Arc::new(Self {
            engines: Mutex::default(),
            make_engine: Box::new(move |features| runtime.engine(features)),
            fingerprint: String::new(),
            recorded: Mutex::default(),
            #[cfg(feature = "sys")]
            table_analysis: Default::default(),
        })
    }
    /// The engines of one command: the runtime's, each passed through `changes`
    /// ([`crate::CommandScope::configure_engines`]).
    pub(crate) fn changed(runtime: Arc<dyn Runtime>, changes: Vec<EngineChange>) -> Arc<Self> {
        // A change is made after the engine is, which the engine does not tell.
        let fingerprint = changes
            .iter()
            .map(EngineChange::fingerprint)
            .collect::<Vec<_>>()
            .join(" ");
        Arc::new(Self {
            engines: Mutex::default(),
            make_engine: Box::new(move |features| {
                // An engine handle owns what is changed on it, such as its tunables: clones
                // of the runtime's engine, here or in other commands, keep theirs.
                let mut engine = runtime.engine(features)?;
                for change in &changes {
                    change
                        .apply(&mut engine)
                        .map_err(|error| anyhow::anyhow!(error))?;
                }
                Ok(engine)
            }),
            fingerprint,
            recorded: Mutex::default(),
            #[cfg(feature = "sys")]
            table_analysis: Default::default(),
        })
    }
    fn engine_with(&self, features: Features) -> anyhow::Result<Engine> {
        let mut engines = self.engines.lock().unwrap();
        if let Some((_, engine)) = engines.iter().find(|(existing, _)| existing == &features) {
            return Ok(engine.clone());
        }
        let engine = (self.make_engine)(&features)?;
        engines.push((features, engine.clone()));
        Ok(engine)
    }
    /// `features` are what a package records for the module that hashes to `hash`.
    pub(crate) fn record_features(&self, hash: ContentHash, features: Features) {
        self.recorded.lock().unwrap().insert(hash, features);
    }
    /// Forgets what a package records for the module that hashes to `hash`. Whether it
    /// recorded anything.
    fn forget_features(&self, hash: ContentHash) -> bool {
        self.recorded.lock().unwrap().remove(&hash).is_some()
    }
    /// The features of the request's source: its package's record of them, or else the
    /// defaults. Engines enable every feature their compiler supports, so the source is not
    /// validated to pick one: compiling it validates it, and a cached module skips both.
    fn features(&self, cx: &SelectCx<'_>) -> Features {
        let recorded = self.recorded.lock().unwrap().get(&cx.hash).cloned();
        recorded.unwrap_or_default()
    }
}

fn load_error(error: anyhow::Error) -> LoadError {
    LoadError::other(Box::<dyn std::error::Error + Send + Sync>::from(error))
}

/// An engine made already that the cache holds the module for, or else the engine of the
/// features its package records, or of the default ones.
impl EngineSelect for CompilationOwner {
    fn select<'a>(&'a self, cx: SelectCx<'a>) -> LocalBoxFuture<'a, Result<Engine, LoadError>> {
        Box::pin(async move {
            let engines: Vec<_> = {
                let engines = self.engines.lock().unwrap();
                engines.iter().map(|(_, engine)| engine.clone()).collect()
            };
            for engine in engines {
                if cx.is_cached(&engine).await {
                    return Ok(engine);
                }
            }
            self.engine_with(self.features(&cx)).map_err(load_error)
        })
    }

    fn fingerprint(&self, _: &Engine) -> Cow<'_, str> {
        self.fingerprint.as_str().into()
    }
}

// The native cross-machine fixture uses 8 MiB. Allow space for multiple
// library sources and their parsed metadata, still bounded per client.
#[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
const DYLINK_CACHE_BYTES: usize = 64 * 1024 * 1024;

/// What the WASIX runner keeps for a client, across its sandboxes and runs.
pub(crate) struct ClientState {
    /// Where the client's runs keep compiled modules: the runtime's. Dropped before the
    /// engines that compiled them. A command with engines of its own keeps its own
    /// ([`command_cache`]).
    pub(crate) module_cache: Arc<dyn ModuleCache>,
    /// Only immutable library preparation is shared. Every guest still binds its
    /// own imports, memory, function tables, globals and thread-local storage.
    #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
    pub(super) dylink_cache: Arc<wasix_runtime::DylinkCache>,
    /// What compiles modules for every run of the client, once per module and engine.
    pub(crate) compiler: Arc<WasixCompiler>,
    pub(crate) compilation: Arc<CompilationOwner>,
    /// The directory of a native client's module cache, which the commands with engines of
    /// their own share; `None` keeps their modules in memory.
    #[cfg_attr(not(feature = "sys"), allow(dead_code))]
    compiled_cache: Option<PathBuf>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) compile_locks: Arc<CompileLocks>,
}

impl ClientState {
    /// The state of a client on `runtime`, whose compiles run on `host`'s blocking threads
    /// and report their steps to `observer`. A native client keeps compiled modules in
    /// `compiled_cache`.
    pub(crate) fn new(
        runtime: &Arc<dyn Runtime>,
        host: Arc<dyn wasix_runtime::Host>,
        observer: Option<ModuleObserver>,
        compiled_cache: Option<PathBuf>,
    ) -> Self {
        Self {
            module_cache: runtime.module_cache(),
            #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
            dylink_cache: Arc::new(
                wasix_runtime::DylinkCache::new(wasix_runtime::DylinkCacheConfig {
                    max_bytes: DYLINK_CACHE_BYTES,
                    ..Default::default()
                })
                .with_forwarders(),
            ),
            compiler: client_compiler(host, observer),
            compilation: CompilationOwner::new(runtime.clone()),
            compiled_cache,
            #[cfg(not(target_arch = "wasm32"))]
            compile_locks: Arc::default(),
        }
    }
}

/// The compiler of a client's runs: [`WasixCompiler`] on `host`'s blocking threads, one
/// compile per module and engine at a time for the whole client, reporting its steps to
/// `observer`.
fn client_compiler(
    host: Arc<dyn wasix_runtime::Host>,
    observer: Option<ModuleObserver>,
) -> Arc<WasixCompiler> {
    let compiler = WasixCompiler::on(host);
    let Some(observer) = observer else {
        return Arc::new(compiler);
    };
    let module_new: ModuleNew = Arc::new(move |engine, wasm, key| {
        compile_observed(engine, wasm, &module_name(key), &observer)
    });
    Arc::new(compiler.with_module_new(module_new))
}

/// How a [`ModuleObserver`] names the module kept under `key`: its first 8 hex digits.
fn module_name(key: CacheKey) -> String {
    key.hash().short_hash()
}

fn compile_observed(
    engine: &Engine,
    wasm: &[u8],
    name: &str,
    observer: &ModuleObserver,
) -> Result<Module, wasmer::CompileError> {
    #[cfg(feature = "sys")]
    if engine.is_sys() {
        use wasmer::sys::NativeEngineExt as _;
        let (observer, name) = (observer.clone(), name.to_owned());
        let progress = wasmer_types::CompilationProgressCallback::new(move |progress| {
            if let (Some(step), Some(steps)) = (progress.phase_step(), progress.phase_step_count())
            {
                observer.notify(&name, ModulePhase::Compiling { step, steps });
            }
            Ok(())
        });
        return engine.new_module_with_progress(wasm, progress);
    }
    let _ = (name, observer);
    Module::new(engine, wasm)
}

/// One lock per module that [`NativeLoader::compile_on_thread`] is loading, for the whole
/// client, so that concurrent runs of a module load it once, one after the other.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub(crate) struct CompileLocks(Mutex<HashMap<ModuleHash, Weak<tokio::sync::Mutex<()>>>>);
#[cfg(not(target_arch = "wasm32"))]
impl CompileLocks {
    fn get(&self, module: ModuleHash) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.0.lock().unwrap();
        locks.retain(|_, lock| lock.strong_count() != 0);
        if let Some(lock) = locks.get(&module).and_then(Weak::upgrade) {
            return lock;
        }
        let lock = Arc::default();
        locks.insert(module, Arc::downgrade(&lock));
        lock
    }
}

/// The loader of one run: the client's [`ModuleLoader`] machinery (its compiler, and its
/// engines and module cache unless the command has engines of its own), checking the programs
/// it starts with the client's [`ModuleValidator`].
pub(crate) struct NativeLoader {
    inner: ModuleLoader,
    engines: Arc<CompilationOwner>,
    validate: Option<ModuleValidator>,
    #[cfg(not(target_arch = "wasm32"))]
    locks: Arc<CompileLocks>,
}
impl NativeLoader {
    /// The loader of a command whose extensions asked for `changes` to its engines.
    pub(crate) fn new(client: &ClientInner, changes: Vec<EngineChange>) -> Arc<Self> {
        let (engines, cache) = if changes.is_empty() {
            (
                client.wasix.compilation.clone(),
                client.wasix.module_cache.clone(),
            )
        } else {
            // An instance takes what was changed, such as its tunables, from its store's
            // engine: the changed engines and the modules they compiled in memory belong to
            // this command, which shares only persisted artifacts with others (keyed apart
            // by the engines' fingerprint).
            (
                CompilationOwner::changed(client.runtime.clone(), changes),
                command_cache(client),
            )
        };
        let mut inner = ModuleLoader::new(cache, engines.clone(), client.wasix.compiler.clone());
        if let Some(observer) = client.module_progress.clone() {
            inner = inner.with_observer(Arc::new(move |key, event| {
                let phase = match event {
                    LoadEvent::Started => ModulePhase::Loading,
                    LoadEvent::Finished => ModulePhase::Finished,
                };
                observer.notify(&module_name(key), phase);
            }));
        }
        Arc::new(Self {
            inner,
            engines,
            validate: client.validate_module.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            locks: client.wasix.compile_locks.clone(),
        })
    }
    /// See [`CompilationOwner::record_features`].
    pub(crate) fn record_features(&self, hash: ContentHash, features: Features) {
        self.engines.record_features(hash, features);
    }
    fn validate(&self, module: &Module) -> anyhow::Result<()> {
        match &self.validate {
            Some(validate) => validate.validate(module),
            None => Ok(()),
        }
    }
    /// The module of `image` on the engine picked for it. A package's record that leaves out
    /// a feature the module uses picks an engine that cannot compile it: such a module loads
    /// on the engine of the default features.
    async fn load_image(
        &self,
        hint: &Engine,
        image: &Image,
    ) -> Result<(Engine, Module), LoadError> {
        match self.inner.load_request(hint, Request::main(image)).await {
            Err(_) if self.engines.forget_features(image.content_hash()) => {
                self.inner.load_request(hint, Request::main(image)).await
            }
            loaded => loaded,
        }
    }
    /// The module of `image`, a program the run starts, checked.
    async fn load_program(&self, hint: &Engine, image: &Image) -> anyhow::Result<(Engine, Module)> {
        let (engine, module) = self.load_image(hint, image).await?;
        self.validate(&module)?;
        Ok((engine, module))
    }
    /// [`Self::load_program`] for the service thread, which starts every command of the
    /// client and must not wait for a compiler or a check: on a thread of its own.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) async fn compile_on_thread(
        self: &Arc<Self>,
        host: &dyn wasix_runtime::Host,
        hint: Engine,
        image: Image,
    ) -> anyhow::Result<(Engine, Module, wasix_runtime::TableAnalysis)> {
        let (send, compiled) = tokio::sync::oneshot::channel();
        let loader = self.clone();
        host.executor().spawn_thread(Box::new(move || {
            Box::pin(async move {
                let module = ModuleHash::from_bytes(*image.content_hash().as_bytes());
                let lock = loader.locks.get(module);
                let guard = lock.lock().await;
                let result = loader
                    .load_program(&hint, &image)
                    .await
                    .map(|(engine, module)| {
                        (
                            engine,
                            module,
                            wasix_runtime::TableAnalysis::scan(image.bytes()),
                        )
                    });
                drop(guard);
                let _ = send.send(result);
            })
        }))?;
        compiled
            .await
            .map_err(|_| anyhow::anyhow!("the thread compiling the module stopped"))?
    }
    /// A JavaScript engine's modules belong to the worker that compiles them.
    #[cfg(target_arch = "wasm32")]
    pub(crate) async fn compile_on_thread(
        self: &Arc<Self>,
        _host: &dyn wasix_runtime::Host,
        hint: Engine,
        image: Image,
    ) -> anyhow::Result<(Engine, Module, wasix_runtime::TableAnalysis)> {
        let (engine, module) = self.load_program(&hint, &image).await?;
        Ok((
            engine,
            module,
            wasix_runtime::TableAnalysis::scan(image.bytes()),
        ))
    }
    /// A module one of the command's extensions compiles ([`crate::CommandScope::compiler`]),
    /// such as one a guest hands the wasm C API: as it is, and unchecked. It keeps its imports
    /// and entry semantics: C API reflection exposes the actual imports and exports, and its
    /// caller supplies the corresponding extern array.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn compile_raw(&self, hint: &Engine, bytes: &[u8]) -> anyhow::Result<Module> {
        let loaded = self.inner.load_request(hint, Request::raw(bytes));
        Ok(futures::executor::block_on(loaded)?.1)
    }
}
/// The module cache of a command with engines of its own: its own memory over the client's
/// cache directory, if it has one. An injected runtime has no cache directory, and a client
/// may turn the disk cache off: those commands keep compiled modules in memory only.
#[cfg_attr(not(feature = "sys"), allow(unused_variables, unused_mut))]
fn command_cache(client: &ClientInner) -> Arc<dyn ModuleCache> {
    let mut cache = wasmer_module_cache::Layered::memory();
    #[cfg(feature = "sys")]
    if let (Some(directory), Some(handle)) = (
        client.wasix.compiled_cache.as_deref(),
        client.services.tokio_handle(),
    ) {
        use wasmer_module_cache::{FileSystemCache, Write};
        let files = FileSystemCache::new(directory, handle);
        cache = cache.with_store(Arc::new(files), Write::Await);
    }
    Arc::new(cache)
}

impl Loader for NativeLoader {
    #[cfg(feature = "sys")]
    fn table_analysis_cache(&self) -> Option<&wasix_runtime::TableAnalysisCache> {
        Some(&self.engines.table_analysis)
    }

    fn load<'a>(
        &'a self,
        engine: &'a Engine,
        image: &'a Image,
    ) -> LocalFuture<'a, Result<(Engine, Module), LoadError>> {
        Box::pin(async move {
            let (engine, module) = self.load_image(engine, image).await?;
            self.validate(&module).map_err(load_error)?;
            Ok((engine, module))
        })
    }

    /// Side modules are not checked.
    fn load_side<'a>(
        &'a self,
        host: &'a dyn wasix_runtime::Host,
        engine: &'a Engine,
        side: SideRequest,
    ) -> LocalFuture<'a, Result<Module, LoadError>> {
        self.inner.load_side(host, engine, side)
    }
}

#[cfg(all(test, feature = "sys"))]
mod recorded_features {
    use super::*;
    use wasmer::sys::{Cranelift, EngineBuilder};
    use wasmer_module_cache::Layered;

    /// A loader whose engines have exactly the features they are asked for, with the
    /// features it was asked for.
    fn loader() -> (NativeLoader, Arc<Mutex<Vec<Features>>>) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let engines = Arc::new(CompilationOwner {
            engines: Mutex::default(),
            make_engine: Box::new({
                let asked = asked.clone();
                move |features| {
                    asked.lock().unwrap().push(features.clone());
                    let builder = EngineBuilder::new(Cranelift::default());
                    Ok(builder.set_features(Some(features.clone())).engine().into())
                }
            }),
            fingerprint: String::new(),
            recorded: Mutex::default(),
            table_analysis: Default::default(),
        });
        let compiler = Arc::new(WasixCompiler::default());
        let loader = NativeLoader {
            inner: ModuleLoader::new(Arc::new(Layered::memory()), engines.clone(), compiler),
            engines,
            validate: None,
            locks: Arc::default(),
        };
        (loader, asked)
    }

    fn load(loader: &NativeLoader, wasm: &[u8]) -> Result<(), LoadError> {
        let (hint, image) = (Engine::default(), Image::copied(wasm.to_vec()));
        futures::executor::block_on(loader.load_image(&hint, &image)).map(drop)
    }

    #[test]
    fn table_analysis_is_owner_local_and_cached_programs_still_run_validation() {
        let (mut first, _) = loader();
        let (other, _) = loader();
        assert!(!std::ptr::eq(
            first.table_analysis_cache().unwrap(),
            other.table_analysis_cache().unwrap(),
        ));
        let image = Image::shared(Arc::new(wat::parse_str("(module)").unwrap()));
        let hint = Engine::default();
        let admit = |loader: &NativeLoader| futures::executor::block_on(loader.load(&hint, &image));
        let (engine, module) = admit(&first).unwrap();
        let (again, cached) = admit(&first).unwrap();
        assert_eq!(engine.id(), again.id());
        assert_eq!(module.info().id.id(), cached.info().id.id());
        first.validate = Some(ModuleValidator::new(|_| anyhow::bail!("rejected on reuse")));
        assert!(
            admit(&first)
                .unwrap_err()
                .to_string()
                .contains("rejected on reuse")
        );
    }

    /// The engine of a module whose package records its features is picked by the record,
    /// and of any other by the default features: no module is validated to pick one.
    #[test]
    fn a_packages_record_of_a_modules_features_picks_its_engine() {
        let (loader, asked) = loader();
        let unrecorded = wat::parse_str("(module)").unwrap();
        load(&loader, &unrecorded).unwrap();

        // A feature the defaults leave out, so only the record can name it.
        let recorded = wat::parse_str("(module (func))").unwrap();
        let mut features = Features::default();
        assert!(!features.tail_call);
        features.tail_call(true);
        loader.record_features(ContentHash::of(&recorded), features.clone());
        load(&loader, &recorded).unwrap();

        assert_eq!(*asked.lock().unwrap(), [Features::default(), features]);
    }

    /// A record that leaves out a feature the module uses does not stop it from loading.
    #[test]
    fn a_record_that_misses_a_feature_gives_way_to_the_defaults() {
        let (loader, asked) = loader();
        let simd = wat::parse_str("(module (func (result v128) (v128.const i64x2 0 0)))").unwrap();
        let mut without = Features::default();
        assert!(without.simd);
        without.simd(false);
        loader.record_features(ContentHash::of(&simd), without.clone());

        load(&loader, &simd).unwrap();
        assert_eq!(*asked.lock().unwrap(), [without, Features::default()]);
    }
}

#[cfg(all(test, feature = "sys", not(target_os = "windows")))]
mod tests {
    use super::{Arc, CompilationOwner, Engine, EngineSelect, Features, ModuleCache, Runtime};
    use futures::future::BoxFuture;
    use std::time::Duration;
    use wasmer_extension::CommandScope;
    use wasmer_module_cache::Layered;
    use wasmer_package::http::{HttpClient, HttpRequest, HttpResponse};

    /// A runtime whose every engine is a clone of one shared engine, as an embedder's
    /// factory may return.
    struct OneEngine(Engine);

    #[derive(Debug)]
    struct NoHttp;
    impl HttpClient for NoHttp {
        fn request(&self, _: HttpRequest) -> BoxFuture<'_, anyhow::Result<HttpResponse>> {
            Box::pin(async { anyhow::bail!("unused") })
        }
    }

    impl Runtime for OneEngine {
        fn host(&self) -> Arc<dyn wlk_host::Host> {
            Arc::new(wlk_host::TokioHost::default())
        }
        fn spawn(&self, _: BoxFuture<'static, ()>) {
            unreachable!("compiling spawns nothing")
        }
        fn sleep(&self, _: Duration) -> BoxFuture<'static, ()> {
            unreachable!("compiling sleeps never")
        }
        fn engine(&self, _: &Features) -> anyhow::Result<Engine> {
            Ok(self.0.clone())
        }
        fn module_cache(&self) -> Arc<dyn ModuleCache> {
            Arc::new(Layered::memory())
        }
        fn http_client(&self) -> Arc<dyn HttpClient + Send + Sync> {
            Arc::new(NoHttp)
        }
    }

    fn tunables(engine: &Engine) -> *const () {
        std::ptr::from_ref(engine.as_sys().tunables()).cast()
    }

    /// The engines of a command whose extension gives each one tunables of its own, as a
    /// binding that charges guest memory to a budget does.
    fn changed(runtime: Arc<dyn Runtime>) -> Arc<CompilationOwner> {
        let mut scope = CommandScope::new();
        scope.configure_engines("own-tunables", |engine| {
            if !engine.is_sys() {
                return Err("needs a native engine".into());
            }
            engine
                .as_sys_mut()
                .set_tunables(wasmer::sys::BaseTunables::new());
            Ok(())
        });
        CompilationOwner::changed(runtime, scope.into_requests().engines)
    }

    #[test]
    fn a_command_changes_its_own_copy_of_the_runtimes_engine() {
        use wasmer::sys::{Cranelift, EngineBuilder};
        let shared: Engine = EngineBuilder::new(Cranelift::default()).engine().into();
        let before = tunables(&shared);
        let owner = changed(Arc::new(OneEngine(shared.clone())));
        let own = owner.engine_with(Features::default()).unwrap();
        assert_ne!(
            tunables(&own),
            before,
            "the command's engine carries the change"
        );
        assert_eq!(
            tunables(&shared),
            before,
            "the runtime's engine keeps its tunables"
        );
        // The copy still shares the compiler state, which tunables are not part of.
        assert_eq!(own.deterministic_id(), shared.deterministic_id());
        // Its modules are keyed apart from those of the unchanged engine.
        assert_eq!(owner.fingerprint(&own), "own-tunables");
    }
}
