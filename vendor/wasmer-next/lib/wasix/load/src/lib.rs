//! Module loading for WASIX: one [`ModuleLoader`] that turns images and side modules into
//! compiled modules through a [`ModuleCache`]. Every module compiles from its bytes as they
//! are.
//!
//! The loader owns an image's identity (its [`ContentHash`]: recorded by its package and
//! trusted, or computed once), the [`CacheKey`] composed from it, and the cache round trip.
//! Which engine compiles an image is an [`EngineSelect`]'s choice, and compiling it on a
//! miss is a [`Compiler`]'s: the CLI, the SDK and the facade plug in their own.

use std::{
    borrow::Cow,
    collections::HashMap,
    sync::{Arc, Mutex},
};

use futures::future::LocalBoxFuture;
use wasix_exec::{Image, LoadError, SideRequest};
use wasmer::{Engine, EngineId, Module};
pub use wasmer_module_cache::{CacheKey, ModuleCache};
use wasmer_types::ModuleHash;
use wlk_host::{Host, LocalFuture};
pub use wlk_syscalls::ContentHash;

/// What a request compiles, which decides how it is keyed. Every kind compiles as it is.
#[derive(Clone, Debug)]
pub enum Kind {
    /// A process image.
    Main,
    /// A side module: `layout` is what its compiled code depends on besides the source
    /// ([`SideRequest::layout`]).
    Side { layout: String },
    /// Any other module, such as a C API guest's nested module or plain wasm.
    Raw,
}

/// A module to load.
pub struct Request<'a> {
    /// The source's: the request's identity. Trusted, as the package that records it is.
    pub hash: ContentHash,
    pub kind: Kind,
    /// The bytes the request compiles on a miss.
    pub source: &'a [u8],
    /// The image the request is for, if any, for an [`EngineSelect`] to look at.
    pub image: Option<&'a Image>,
}

impl<'a> Request<'a> {
    /// A process image.
    pub fn main(image: &'a Image) -> Self {
        let mut request = Self::new(image.content_hash(), Kind::Main, image.bytes());
        request.image = Some(image);
        request
    }

    /// `source`, compiled as it is.
    pub fn raw(source: &'a [u8]) -> Self {
        Self::new(ContentHash::of(source), Kind::Raw, source)
    }

    /// The side module `source`, which hashes to `hash`, with `layout` as dylink's
    /// [`SideRequest`] or `prepare_side_for_prewarm` give it.
    pub fn side(hash: ContentHash, layout: String, source: &'a [u8]) -> Self {
        Self::new(hash, Kind::Side { layout }, source)
    }

    fn new(hash: ContentHash, kind: Kind, source: &'a [u8]) -> Self {
        let image = None;
        Self {
            hash,
            kind,
            source,
            image,
        }
    }
}

/// Picks the engine a request compiles on: engine and backend policy. Asked for main and raw
/// requests ([`ModuleLoader::load_request`]); side modules compile on their main's engine.
pub trait EngineSelect: Send + Sync {
    fn select<'a>(&'a self, cx: SelectCx<'a>) -> LocalBoxFuture<'a, Result<Engine, LoadError>>;

    /// What changes the code `engine` compiles but the engine does not tell: options, and any
    /// tunables applied to it after selection. Goes into every key for that engine.
    fn fingerprint(&self, engine: &Engine) -> Cow<'_, str> {
        let _ = engine;
        "".into()
    }
}

/// The engine the request came with: the one its process ran on.
pub struct HintEngine;

impl EngineSelect for HintEngine {
    fn select<'a>(&'a self, cx: SelectCx<'a>) -> LocalBoxFuture<'a, Result<Engine, LoadError>> {
        Box::pin(async move { Ok(cx.hint.clone()) })
    }
}

/// What an [`EngineSelect`] picks by.
pub struct SelectCx<'a> {
    /// The engine the request came with.
    pub hint: &'a Engine,
    pub hash: ContentHash,
    pub image: Option<&'a Image>,
    request: &'a Request<'a>,
    loader: &'a ModuleLoader,
}

impl SelectCx<'_> {
    /// Whether the cache holds the request's module for `engine`.
    pub async fn is_cached(&self, engine: &Engine) -> bool {
        let key = self.loader.key(engine, self.request);
        let cache = &self.loader.cache;
        cache.contains(key, engine).await.unwrap_or(false)
    }

    /// The request's source.
    pub fn source(&self) -> &[u8] {
        self.request.source
    }
}

/// Compiles a request's source as it is, only on a miss.
pub trait Compiler: Send + Sync {
    /// The version of what the compiler makes of an input; goes into every key.
    fn version(&self) -> Cow<'_, str>;

    fn compile<'a>(
        &'a self,
        request: CompileRequest<'a>,
    ) -> LocalBoxFuture<'a, Result<Compiled, LoadError>>;
}

/// What a [`Compiler`] compiles: `input` of `kind` for `key`, on `engine`.
pub struct CompileRequest<'a> {
    pub engine: &'a Engine,
    pub kind: &'a Kind,
    pub key: CacheKey,
    pub input: Cow<'a, [u8]>,
}

/// What a [`Compiler`] made.
pub struct Compiled {
    pub module: Module,
    /// Whether this compile made the module, rather than a concurrent one of the same key
    /// ([`CompileFlights`]): only a fresh module is saved to the cache.
    pub fresh: bool,
}

/// The slot the first compile of a key fills for the loads waiting on it.
type Flight = Arc<futures::lock::Mutex<Option<Result<Module, Arc<LoadError>>>>>;

/// One compile per [`CacheKey`] and engine instance at a time, for a [`Compiler`]: concurrent
/// loads of the same module on the same engine, such as parallel `dlopen`s of one library,
/// wait for the first one's compile. Another engine instance never gets that module: its code
/// lives in the engine that compiled it.
#[derive(Default)]
pub struct CompileFlights {
    flights: Mutex<HashMap<(CacheKey, EngineId), Flight>>,
}

impl CompileFlights {
    /// What `compile` makes for `key` on `engine`, or what a concurrent compile made.
    pub async fn run(
        &self,
        key: CacheKey,
        engine: &Engine,
        compile: impl Future<Output = Result<Compiled, LoadError>>,
    ) -> Result<Compiled, LoadError> {
        let id = (key, engine.id());
        let flight = self.flights.lock().unwrap().entry(id).or_default().clone();
        let mut slot = flight.lock().await;
        let result = match &*slot {
            Some(Ok(module)) => Ok(Compiled {
                module: module.clone(),
                fresh: false,
            }),
            Some(Err(error)) => Err(LoadError::other(error.clone())),
            None => match compile.await {
                Ok(compiled) => {
                    *slot = Some(Ok(compiled.module.clone()));
                    Ok(compiled)
                }
                Err(error) => {
                    let error = Arc::new(error);
                    *slot = Some(Err(error.clone()));
                    Err(LoadError::other(error))
                }
            },
        };
        drop(slot);
        let mut flights = self.flights.lock().unwrap();
        // The map's and this caller's are the only references: nobody else waits.
        if Arc::strong_count(&flight) <= 2 {
            flights.remove(&id);
        }
        result
    }
}

/// The version of what [`WasixCompiler`] makes of an input.
const COMPILE_VERSION: u32 = 3;

/// What makes a module of a compiler input, such as with a progress report.
pub type ModuleNew =
    Arc<dyn Fn(&Engine, &[u8], CacheKey) -> Result<Module, wasmer::CompileError> + Send + Sync>;

/// The WASIX compiler: every input as it is, compiled on its host's blocking threads when it
/// has one, once per key and engine at a time.
#[derive(Default)]
pub struct WasixCompiler {
    host: Option<Arc<dyn Host>>,
    module_new: Option<ModuleNew>,
    flights: CompileFlights,
}

impl WasixCompiler {
    /// Compiling on `host`'s blocking threads.
    pub fn on(host: Arc<dyn Host>) -> Self {
        let host = Some(host);
        Self {
            host,
            ..Self::default()
        }
    }

    /// Makes modules with `module_new` instead of [`Module::new`].
    pub fn with_module_new(mut self, module_new: ModuleNew) -> Self {
        self.module_new = Some(module_new);
        self
    }

    /// [`Compiler::version`] of compilers that compile every input as it is, as this one
    /// does. Until version 3 a dynamically linked module was rewritten before it compiled:
    /// no cache may serve a module made that way.
    pub fn version() -> String {
        format!("asbuilt{COMPILE_VERSION}")
    }

    fn compile_now(
        module_new: Option<&ModuleNew>,
        engine: &Engine,
        key: CacheKey,
        input: &[u8],
    ) -> Result<Compiled, LoadError> {
        let module = match module_new {
            Some(module_new) => module_new(engine, input, key),
            None => Module::new(engine, input),
        }?;
        let fresh = true;
        Ok(Compiled { module, fresh })
    }
}

impl Compiler for WasixCompiler {
    fn version(&self) -> Cow<'_, str> {
        Self::version().into()
    }

    fn compile<'a>(
        &'a self,
        request: CompileRequest<'a>,
    ) -> LocalBoxFuture<'a, Result<Compiled, LoadError>> {
        let CompileRequest {
            engine, key, input, ..
        } = request;
        Box::pin(self.flights.run(key, engine, async move {
            match &self.host {
                #[cfg(not(target_arch = "wasm32"))]
                Some(host) => {
                    let (engine, input) = (engine.clone(), input.into_owned());
                    let module_new = self.module_new.clone();
                    let compile =
                        move || Self::compile_now(module_new.as_ref(), &engine, key, &input);
                    host.executor().run_blocking(compile).await
                }
                _ => Self::compile_now(self.module_new.as_ref(), engine, key, &input),
            }
        }))
    }
}

/// A check of every module before a process runs it, such as of the WASI versions it imports.
pub type Check = Arc<dyn Fn(&Module) -> Result<(), LoadError> + Send + Sync>;

/// Where a load of the module kept under a key is ([`ModuleLoader::with_observer`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadEvent {
    /// Looking in the cache, then compiling on a miss.
    Started,
    /// Loaded, or failed to: however the load ended, a dropped future included.
    Finished,
}

/// Told of every load's [`LoadEvent`]s, on the thread that loads.
pub type Observe = Arc<dyn Fn(CacheKey, LoadEvent) + Send + Sync>;

/// The loader: [`Request`]s to modules through one [`ModuleCache`], with an [`EngineSelect`]
/// and a [`Compiler`]. It keeps no maps of its own: in-memory reuse is the cache's, compile
/// single-flight the compiler's.
pub struct ModuleLoader {
    cache: Arc<dyn ModuleCache>,
    engines: Arc<dyn EngineSelect>,
    compiler: Arc<dyn Compiler>,
    check: Option<Check>,
    observe: Option<Observe>,
}

impl ModuleLoader {
    pub fn new(
        cache: Arc<dyn ModuleCache>,
        engines: Arc<dyn EngineSelect>,
        compiler: Arc<dyn Compiler>,
    ) -> Self {
        let (check, observe) = (None, None);
        Self {
            cache,
            engines,
            compiler,
            check,
            observe,
        }
    }

    /// The cache modules are kept in.
    pub fn cache(&self) -> &Arc<dyn ModuleCache> {
        &self.cache
    }

    /// Runs `check` on every module, found or compiled, before it is used.
    pub fn with_check(mut self, check: Check) -> Self {
        self.check = Some(check);
        self
    }

    /// Tells `observe` when each load starts and ends, such as to report progress.
    pub fn with_observer(mut self, observe: Observe) -> Self {
        self.observe = Some(observe);
        self
    }

    /// The module for `request`, with the engine the [`EngineSelect`] picked for it.
    pub async fn load_request(
        &self,
        hint: &Engine,
        request: Request<'_>,
    ) -> Result<(Engine, Module), LoadError> {
        let (hash, image, loader) = (request.hash, request.image, self);
        let cx = SelectCx {
            hint,
            hash,
            image,
            request: &request,
            loader,
        };
        let engine = self.engines.select(cx).await?;
        let module = self.load_on(&engine, request).await?;
        Ok((engine, module))
    }

    /// Where `request`'s module is kept for `engine`: what it compiles from (its source's
    /// hash and the request's layout), how (the compiler's version, the engine's settings,
    /// the selector's fingerprint), and as what kind.
    pub fn key(&self, engine: &Engine, request: &Request<'_>) -> CacheKey {
        let (kind, layout) = match &request.kind {
            Kind::Main => ("main", ""),
            Kind::Side { layout } => ("side", layout.as_str()),
            Kind::Raw => ("raw", ""),
        };
        let version = self.compiler.version();
        let source = ModuleHash::from_bytes(*request.hash.as_bytes());
        let engine_config = engine_config(engine);
        let fingerprint = self.engines.fingerprint(engine);
        CacheKey::from_hash(ModuleHash::new(format!(
            "wasixv2/v1/{kind}/{version}/{source}/{layout}/{engine_config}/{fingerprint}"
        )))
    }

    /// The module for `request` on `engine`, such as a side module's on its main's engine.
    pub async fn load_on(
        &self,
        engine: &Engine,
        request: Request<'_>,
    ) -> Result<Module, LoadError> {
        let key = self.key(engine, &request);
        /// Reports the end however the load ends: an error, a panic or a dropped future.
        struct Finish<'a>(&'a Observe, CacheKey);
        impl Drop for Finish<'_> {
            fn drop(&mut self) {
                (self.0)(self.1, LoadEvent::Finished);
            }
        }
        let _finish = self.observe.as_ref().map(|observe| {
            observe(key, LoadEvent::Started);
            Finish(observe, key)
        });
        let cached = self.cache.load(key, engine).await.unwrap_or_else(|error| {
            tracing::warn!(%key, error = &error as &dyn std::error::Error, "Unable to load the cached module");
            None
        });
        let module = match cached {
            Some(module) => module,
            // A recorded hash is trusted on a miss too: the bytes are never hashed again.
            None => {
                self.compile(engine, key, &request.kind, request.source)
                    .await?
            }
        };
        if let Some(check) = &self.check {
            check(&module)?;
        }
        Ok(module)
    }

    async fn compile(
        &self,
        engine: &Engine,
        key: CacheKey,
        kind: &Kind,
        source: &[u8],
    ) -> Result<Module, LoadError> {
        let input = Cow::Borrowed(source);
        let request = CompileRequest {
            engine,
            kind,
            key,
            input,
        };
        let Compiled { module, fresh } = self.compiler.compile(request).await?;
        // A module another load compiled was saved by that load.
        if fresh && let Err(error) = self.cache.save(key, engine, &module).await {
            tracing::warn!(%key, error = &error as &dyn std::error::Error, "Unable to cache the compiled module");
        }
        Ok(module)
    }
}

impl std::fmt::Debug for ModuleLoader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModuleLoader")
            .field("cache", &self.cache)
            .finish_non_exhaustive()
    }
}

impl wasix_exec::Loader for ModuleLoader {
    fn load<'a>(
        &'a self,
        engine: &'a Engine,
        image: &'a Image,
    ) -> LocalFuture<'a, Result<(Engine, Module), LoadError>> {
        Box::pin(self.load_request(engine, Request::main(image)))
    }

    fn load_side<'a>(
        &'a self,
        host: &'a dyn Host,
        engine: &'a Engine,
        side: SideRequest,
    ) -> LocalFuture<'a, Result<Module, LoadError>> {
        let SideRequest {
            hash,
            layout,
            image,
        } = side;
        // The compiler owns where it compiles ([`WasixCompiler::on`]).
        let _ = host;
        Box::pin(async move {
            let request = Request::side(hash, layout, image.bytes());
            self.load_on(engine, request).await
        })
    }
}

/// The settings of `engine` that change what it compiles and that a cache's engine partition
/// (its `deterministic_id`) leaves out, with the serialized artifact's version.
fn engine_config(engine: &Engine) -> String {
    let (id, artifact) = (engine.deterministic_id(), wasmer_types::ARTIFACT_VERSION);
    #[cfg(feature = "sys")]
    if engine.is_sys() {
        let sys = engine.as_sys();
        let target = sys.target();
        let features = sys.inner().features().clone();
        let (triple, cpu) = (target.triple(), target.cpu_features());
        return format!("{id} v{artifact} {triple} {cpu:?} {features:?}");
    }
    format!("{id} v{artifact}")
}

#[cfg(test)]
mod tests;
