//! Turning executables and side modules into compiled modules. An embedder plugs in a
//! [`Loader`] to pick the engine per executable and to cache compiled modules. With the ABIs it
//! serves, the loader is what Linux's binary format handlers are: [`Abis`](crate::Abis) answers
//! the kernel's [`Binfmt`](wlk_syscalls::Binfmt) questions from the loader's
//! [`Loader::probe`] and the ABIs' import checks, before `execve`'s point of no return.

use std::error::Error;

use wasmer::{CompileError, Engine, Module};
use wlk_host::{Host, LocalFuture};
use wlk_syscalls::{ContentHash, Errno, Image};

/// Why a [`Loader`] could not produce a module.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    /// The image is in no format the loader runs. From [`Loader::probe`], `execve` fails with
    /// the errno (normally `ENOEXEC`) and the caller keeps its image.
    #[error("not an executable format the loader runs ({0:?})")]
    Format(Errno),
    /// Anything else, such as a module that does not compile.
    #[error(transparent)]
    Other(Box<dyn Error + Send + Sync>),
}

impl LoadError {
    /// [`LoadError::Other`] for `err`.
    pub fn other(err: impl Into<Box<dyn Error + Send + Sync>>) -> Self {
        Self::Other(err.into())
    }
}

impl From<CompileError> for LoadError {
    fn from(err: CompileError) -> Self {
        Self::other(err)
    }
}

/// Compiles process images and their dynamically linked side modules.
pub trait Loader: Send + Sync {
    /// Whether an image whose file starts with `header` (its first
    /// [`BINPRM_BUF_SIZE`](wlk_syscalls::BINPRM_BUF_SIZE) bytes, or all of a shorter file)
    /// is in a format [`Loader::load`] handles. `execve` asks before it reads the rest of the
    /// file, so an image this refuses with [`LoadError::Format`] fails `execve` instead of
    /// killing the process. By default, a WebAssembly binary: wasm's magic and version 1.
    fn probe(&self, header: &[u8]) -> Result<(), LoadError> {
        match header.starts_with(WASM_HEADER) {
            true => Ok(()),
            false => Err(LoadError::Format(Errno::ENOEXEC)),
        }
    }

    /// The module for `image`, a WebAssembly binary the kernel loaded for a process that ran
    /// on `engine` until now, compiled as it is, and the engine that compiled it, which the
    /// image's instances run on. A loader that caches keys by [`Image::content_hash`].
    fn load<'a>(
        &'a self,
        engine: &'a Engine,
        image: &'a Image,
    ) -> LocalFuture<'a, Result<(Engine, Module), LoadError>>;

    /// Optional host-owned storage for table analysis after a successful load.
    /// Each image still runs the loader's checks and its own instantiation hooks.
    fn table_analysis_cache(&self) -> Option<&crate::table_analysis::TableAnalysisCache> {
        None
    }

    /// Load or compile a side module on `engine`, its main instance's, from `side.image` as it
    /// is. A loader that caches keys by `side.hash` and `side.layout`.
    /// Implement this to support dylink with a custom loader.
    fn load_side<'a>(
        &'a self,
        host: &'a dyn Host,
        engine: &'a Engine,
        side: SideRequest,
    ) -> LocalFuture<'a, Result<Module, LoadError>> {
        let _ = (host, engine, side);
        Box::pin(async { Err(LoadError::other("loader does not support side modules")) })
    }
}

/// A side module for [`Loader::load_side`].
pub struct SideRequest {
    /// The side module's image's.
    pub hash: ContentHash,
    /// What its compiled code depends on besides the image: the memory styles it compiles for.
    pub layout: String,
    /// The side module, compiled as it is.
    pub image: Image,
}

/// The preamble of a WebAssembly module: the magic and version 1. Components (a later
/// version) are a different format.
const WASM_HEADER: &[u8] = b"\0asm\x01\0\0\0";

/// The default [`Loader`]: [`crate::load`] with the engine the process ran on, without a cache.
pub struct Compile;

impl Loader for Compile {
    fn load<'a>(
        &'a self,
        engine: &'a Engine,
        image: &'a Image,
    ) -> LocalFuture<'a, Result<(Engine, Module), LoadError>> {
        Box::pin(async move { Ok((engine.clone(), crate::load(engine, image.bytes())?)) })
    }

    fn load_side<'a>(
        &'a self,
        host: &'a dyn Host,
        engine: &'a Engine,
        side: SideRequest,
    ) -> LocalFuture<'a, Result<Module, LoadError>> {
        let image = side.image;
        Box::pin(async move {
            #[cfg(not(target_arch = "wasm32"))]
            let module = {
                let engine = engine.clone();
                host.executor()
                    .run_blocking(move || Ok::<_, LoadError>(Module::new(&engine, image.bytes())?))
                    .await?
            };
            #[cfg(target_arch = "wasm32")]
            let module = {
                let _ = host;
                // A JS engine and its modules belong to the current realm.
                Module::new(engine, image.bytes())?
            };
            Ok(module)
        })
    }
}
