//! Per-instance state behind the GUI imports.

use std::sync::Arc;

use wasmer::StoreMut;

use crate::abi::Handle;
use crate::host::Host;

/// Whether the system has work for the thread that asks: a signal, or the
/// end of its process.
pub(crate) use wasmer_extension::PendingWork;

/// Finds the [`PendingWork`] of an instance's current thread. Asked on every
/// call: an instance can change threads, as it does for a `vfork`.
pub(crate) type FindPendingWork = Box<dyn Fn(&mut StoreMut<'_>) -> Arc<dyn PendingWork> + Send>;

/// One of these backs the imports of each guest wasm instance: the main
/// module of a process, every thread it spawns and every library it loads
/// each get their own.
pub struct GuiEnv {
    /// The instance's linear memory, known once the instance exists.
    pub(crate) memory: Option<wasmer::Memory>,
    /// What the instances of one scope share. This is what lets a handle
    /// created on one guest thread work on another.
    pub(crate) host: Arc<Host>,
    /// The GUI instances this wasm instance created and has not destroyed.
    pub(crate) owned: Vec<Handle>,
    /// How a call that blocks notices that the system wants the thread back,
    /// where the runtime tells.
    pub(crate) pending_work: Option<FindPendingWork>,
    /// The runtime's own yield, where these imports sit beside the system's.
    /// A program's signals are delivered where it enters the system, and
    /// asking for events is not that: the host makes the call for it (see
    /// [`let_signals_in`](crate::host::let_signals_in)).
    pub(crate) system_yield: Option<wasmer::Function>,
    /// When the host last made that call, on [`crate::clock`].
    pub(crate) yielded: Option<std::time::Duration>,
}

impl GuiEnv {
    pub(crate) fn new(host: Arc<Host>) -> Self {
        Self {
            memory: None,
            host,
            owned: Vec::new(),
            pending_work: None,
            system_yield: None,
            yielded: None,
        }
    }
}

impl GuiEnv {
    /// Ends what the wasm instance created and lets go of its store's objects.
    pub(crate) fn release(&mut self) {
        for instance in self.owned.drain(..) {
            self.host.destroy_instance(instance);
        }
        self.memory = None;
        self.pending_work = None;
        self.system_yield = None;
    }
}

impl Drop for GuiEnv {
    /// A program that ends without tidying up (most do: they just exit) must
    /// not leave its windows behind. What a wasm instance created goes when
    /// that instance goes, which for a process is when its threads end.
    fn drop(&mut self) {
        self.release();
    }
}
