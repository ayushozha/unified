//! Per-instance state behind the WebGPU imports.

#[cfg(not(target_arch = "wasm32"))]
use std::sync::Arc;

/// Whether the system has work for the thread that asks: a signal, or the
/// end of its process.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use wasmer_extension::PendingWork;

/// Finds the [`PendingWork`] of an instance's current thread. Asked on every
/// call: an instance can change threads, as it does for a `vfork`.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) type FindPendingWork =
    Box<dyn Fn(&mut wasmer::StoreMut<'_>) -> Arc<dyn PendingWork> + Send>;

/// One of these backs the imports of each guest instance (the process's main
/// module and every thread it spawns each get their own).
pub struct WebGpuEnv {
    /// The instance's linear memory, known once the instance exists.
    pub(crate) memory: Option<wasmer::Memory>,
    /// The process-wide host state. Threads of one process share it, which is
    /// what lets a handle created on one guest thread work on another.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) host: Option<Arc<crate::host::Host>>,
    /// How a call that blocks notices that the system wants the thread back,
    /// where the runtime tells.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) pending_work: Option<FindPendingWork>,
    /// The JavaScript host whose functions are this instance's imports. Held
    /// here so that it lives exactly as long as the instance.
    #[cfg(all(target_arch = "wasm32", feature = "js"))]
    pub(crate) js_host: Option<crate::web::JsHost>,
}

impl WebGpuEnv {
    /// Lets go of the store's objects and of the process's host state.
    pub(crate) fn release(&mut self) {
        *self = Self::new();
    }

    pub(crate) fn new() -> Self {
        Self {
            memory: None,
            #[cfg(not(target_arch = "wasm32"))]
            host: None,
            #[cfg(not(target_arch = "wasm32"))]
            pending_work: None,
            #[cfg(all(target_arch = "wasm32", feature = "js"))]
            js_host: None,
        }
    }
}
