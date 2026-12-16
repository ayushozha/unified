//! The host a client runs on. Native clients use [`Wasmer::new`](crate::Wasmer::new);
//! other embedders (such as the JavaScript bindings) supply their own [`Runtime`] to
//! [`Wasmer::with_runtime`](crate::Wasmer::with_runtime). The SDK never asks where it runs.
use std::{fmt, sync::Arc, time::Duration};

use futures::future::BoxFuture;
use wasmer::Engine;
use wasmer_module_cache::ModuleCache;
use wasmer_package::{http::HttpClient, loader::PackageCache, resolver::QueryCache};
use wasmer_types::Features;
pub use wlk_host::{Executor, Host, LocalFuture, ThreadStart};

/// Clocks, threads, engines, downloads and caches for one client.
///
/// [`Runtime::host`] runs everything the SDK drives itself: one long-lived service thread
/// (started with [`Executor::spawn_thread`]) owns kernels and machines, and guest threads
/// start from there. Work that only needs to be `Send`, such as filesystem provider
/// callbacks, goes to [`Runtime::spawn`] and must make progress while that thread waits.
pub trait Runtime: Send + Sync + 'static {
    /// Clocks, timers, entropy and the executor for SDK services, kernels and guests.
    fn host(&self) -> Arc<dyn Host>;
    /// Runs `future` to completion in the background, off the SDK service thread.
    fn spawn(&self, future: BoxFuture<'static, ()>);
    /// Completes once `duration` has passed. Used for command deadlines and grace periods.
    fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()>;
    /// An engine that compiles modules using `features`. Called once per feature set. The
    /// SDK does not validate a module to learn its features: it asks for the default ones,
    /// or those its package records, so an engine should enable every feature its compiler
    /// supports besides.
    fn engine(&self, features: &Features) -> anyhow::Result<Engine>;
    /// Where compiled modules are kept between runs, such as a
    /// [`Layered`](wasmer_module_cache::Layered) stack of in-memory and persistent
    /// layers.
    fn module_cache(&self) -> Arc<dyn ModuleCache>;
    /// The client registry queries and package downloads use.
    fn http_client(&self) -> Arc<dyn HttpClient + Send + Sync>;
    /// Persistent storage for downloaded packages. `None` keeps them in memory only.
    fn package_cache(&self) -> Option<Arc<dyn PackageCache>> {
        None
    }
    /// Persistent storage for registry query results. `None` asks the registry each time.
    fn query_cache(&self) -> Option<Arc<dyn QueryCache>> {
        None
    }
    /// Opens the host network of one sandbox: the kernel backend that carries what the
    /// sandbox's programs send out of it. A runtime whose host has sockets the kernel
    /// cannot open itself brings them this way, as the JavaScript bindings bring Node's.
    ///
    /// Called once for each sandbox whose network exits at
    /// [`Network::host`](crate::net::Network::host), when the sandbox is created. Each
    /// call returns a new backend, for that sandbox only. `closed` completes when the
    /// sandbox closes, and the backend then ends what it still runs. The sandbox's layers
    /// wrap the backend, and `localhost` and the listeners of the sandbox's programs stay
    /// the sandbox's own.
    ///
    /// `None`, the default, leaves the sandbox the client's own host network: the
    /// kernel's host sockets on a native client on Unix, and none on a client that runs
    /// on its embedder's runtime, where creating the sandbox then fails. A native client
    /// off Unix has no host network and does not ask.
    fn open_host_network(
        &self,
        closed: BoxFuture<'static, ()>,
    ) -> Option<Arc<dyn wlk_vnet::Backend>> {
        drop(closed);
        None
    }
}

/// Builds the engine that compiles modules using a set of Wasm features, for native
/// clients ([`WasmerConfig::engine`](crate::WasmerConfig::engine)).
///
/// The SDK calls it once for each distinct feature set it compiles, and keeps what it
/// returns. Each call may pick another compiler backend, such as one that supports the
/// features. A command whose extensions change its engines
/// ([`CommandScope::configure_engines`](crate::CommandScope::configure_engines)) calls
/// it again, once per feature set, and makes the change on its own copy of the engine.
#[derive(Clone)]
pub struct EngineFactory(Arc<MakeEngine>);

type MakeEngine = dyn Fn(&Features) -> anyhow::Result<Engine> + Send + Sync;

impl EngineFactory {
    pub fn new(
        factory: impl Fn(&Features) -> anyhow::Result<Engine> + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(factory))
    }

    /// The engine for modules using `features`.
    ///
    /// # Errors
    ///
    /// Whatever the factory returns.
    pub fn engine(&self, features: &Features) -> anyhow::Result<Engine> {
        (self.0)(features)
    }
}

impl fmt::Debug for EngineFactory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EngineFactory")
    }
}

/// Checks each program a run starts: its command, `execve` targets and precompiled modules
/// ([`WasmerConfig::validate_module`](crate::WasmerConfig::validate_module)). An error fails
/// that program as a compile error would. It does not see dynamically linked side modules,
/// or the modules a command's extensions compile, such as those a guest hands the wasm C API.
#[derive(Clone)]
pub struct ModuleValidator(Arc<CheckModule>);

type CheckModule = dyn Fn(&wasmer::Module) -> anyhow::Result<()> + Send + Sync;

impl ModuleValidator {
    pub fn new(
        check: impl Fn(&wasmer::Module) -> anyhow::Result<()> + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(check))
    }

    /// Checks `module`.
    ///
    /// # Errors
    ///
    /// Whatever the check returns.
    pub fn validate(&self, module: &wasmer::Module) -> anyhow::Result<()> {
        (self.0)(module)
    }
}

impl fmt::Debug for ModuleValidator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ModuleValidator")
    }
}

/// How far a module is on its way from the compiled-module cache or the compiler.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModuleProgress {
    /// Identifies the module: the first 8 hex digits of its hash.
    pub module: String,
    pub phase: ModulePhase,
}

/// The phase a [`ModuleProgress`] reports.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ModulePhase {
    /// Looking in the cache, then compiling. Compilers that report no steps, such as
    /// V8's, stay here.
    Loading,
    /// Compiling, with `step` of `steps` done. A module may go through several series
    /// of steps.
    Compiling { step: u64, steps: u64 },
    /// Loaded, or failed to.
    Finished,
}

/// Observes every module a client's runs load, side modules and those their extensions compile
/// included ([`WasmerConfig::module_progress`](crate::WasmerConfig::module_progress)).
///
/// It is called on the threads that load modules, several at once for a concurrent
/// compiler, and delays them, so it should return quickly.
#[derive(Clone)]
#[cfg_attr(not(feature = "wasix"), allow(dead_code))]
pub struct ModuleObserver(Arc<ObserveModule>);

type ObserveModule = dyn Fn(ModuleProgress) + Send + Sync;

impl ModuleObserver {
    pub fn new(observe: impl Fn(ModuleProgress) + Send + Sync + 'static) -> Self {
        Self(Arc::new(observe))
    }

    #[cfg_attr(not(feature = "wasix"), allow(dead_code))]
    pub(crate) fn notify(&self, module: &str, phase: ModulePhase) {
        (self.0)(ModuleProgress {
            module: module.to_owned(),
            phase,
        });
    }
}

impl fmt::Debug for ModuleObserver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ModuleObserver")
    }
}

#[cfg(feature = "sys")]
pub(crate) use native::NativeRuntime;

#[cfg(feature = "sys")]
mod native {
    use super::{
        Arc, BoxFuture, Duration, Engine, EngineFactory, Features, Host, ModuleCache, Runtime,
    };
    use std::path::Path;
    use wasmer_module_cache::{FileSystemCache, Layered, Write};
    use wasmer_package::http::HttpClient;

    /// The native defaults: tokio, the client's cache directories, and the engines of
    /// [`crate::WasmerConfig::engine`], or else Cranelift (V8 on Windows).
    pub(crate) struct NativeRuntime {
        handle: tokio::runtime::Handle,
        http_client: Arc<dyn HttpClient + Send + Sync>,
        module_cache: Arc<dyn ModuleCache>,
        engine: Option<EngineFactory>,
    }

    impl NativeRuntime {
        /// Compiled modules stay on disk under `compiled_cache`, or in memory when it
        /// is `None`.
        pub(crate) fn new(
            handle: tokio::runtime::Handle,
            http_client: Arc<dyn HttpClient + Send + Sync>,
            compiled_cache: Option<&Path>,
            engine: Option<EngineFactory>,
        ) -> Self {
            let mut module_cache = Layered::memory();
            if let Some(directory) = compiled_cache {
                let files = FileSystemCache::new(directory, handle.clone());
                module_cache = module_cache.with_store(Arc::new(files), Write::Await);
            }
            let module_cache: Arc<dyn ModuleCache> = Arc::new(module_cache);
            Self {
                handle,
                http_client,
                module_cache,
                engine,
            }
        }
    }

    impl Runtime for NativeRuntime {
        fn host(&self) -> Arc<dyn Host> {
            Arc::new(wlk_host::TokioHost::default())
        }
        fn spawn(&self, future: BoxFuture<'static, ()>) {
            self.handle.spawn(future);
        }
        fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()> {
            let sleep = {
                let _entered = self.handle.enter();
                tokio::time::sleep(duration)
            };
            Box::pin(sleep)
        }
        fn engine(&self, features: &Features) -> anyhow::Result<Engine> {
            match &self.engine {
                Some(factory) => factory.engine(features),
                None => Ok(native_engine(features)),
            }
        }
        fn module_cache(&self) -> Arc<dyn ModuleCache> {
            self.module_cache.clone()
        }
        fn http_client(&self) -> Arc<dyn HttpClient + Send + Sync> {
            self.http_client.clone()
        }
    }

    /// The default engine for `features`: Cranelift with every feature it supports besides,
    /// and the polls through which a kill ends a guest that makes no syscalls
    /// (docs/architecture/execution.md#force-kill), or V8 on Windows.
    fn native_engine(features: &Features) -> Engine {
        #[cfg(not(target_os = "windows"))]
        {
            use wasmer::sys::{CompilerConfig as _, Cranelift, EngineBuilder, Target};
            let mut config = Cranelift::default();
            config.enable_host_interrupts(true);
            let mut enabled = config.supported_features_for_target(&Target::default());
            enabled.extend(features);
            EngineBuilder::new(config)
                .set_features(Some(enabled))
                .engine()
                .into()
        }
        #[cfg(target_os = "windows")]
        {
            let _ = features;
            wasmer::v8::V8::new().into()
        }
    }
}
