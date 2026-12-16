//! One call into the initialized starts of WASI environments, as a WASIX v2 host entry.

use std::{
    any::Any,
    rc::{Rc, Weak},
};
use wasix_exec::{
    HostEnvironment,
    asyncify::{HostEntryCleanup, HostEntryFuture, HostEntryToken},
};
use wasix_runtime::MachineSyscalls;
use wasmer_api::{Function, RuntimeError, SharedStore, Value};

pub(super) struct Scope {
    entry: HostEntryCleanup<MachineSyscalls>,
    /// What the entry names as its owner. The layer is the only caller of a store's guests,
    /// so there is no other owner to tell it from.
    owner: Rc<dyn Any>,
}

impl Scope {
    pub(super) fn open(
        environments: Vec<HostEnvironment<MachineSyscalls>>,
        store: SharedStore,
    ) -> Self {
        Self {
            entry: HostEntryCleanup::new(environments, store),
            owner: Rc::new(()),
        }
    }

    /// Calls `function`, and carries out the unwinds and rewinds its guest asks for.
    pub(super) async fn call(
        &self,
        function: &Function,
        args: &[Value],
    ) -> Result<Box<[Value]>, RuntimeError> {
        self.entry
            .call(
                function,
                args,
                Rc::downgrade(&self.owner),
                invoke,
                authorize,
            )
            .await
    }

    /// Ends the entry, once the call and every call it made are over.
    pub(super) async fn finish(&self) {
        self.entry.finish(|dispose| dispose()).await;
    }
}

/// The guest call of an entry: a call on the store the layer shares.
fn invoke(
    function: Function,
    mut store: SharedStore,
    args: Vec<Value>,
    _owner: Option<Weak<dyn Any>>,
    _token: HostEntryToken,
    _row: usize,
) -> HostEntryFuture {
    Box::pin(async move { function.call_async(&mut store, &args).await })
}

fn authorize(
    _owner: Option<Weak<dyn Any>>,
    _token: &HostEntryToken,
    _row: usize,
) -> Result<(), RuntimeError> {
    Ok(())
}
