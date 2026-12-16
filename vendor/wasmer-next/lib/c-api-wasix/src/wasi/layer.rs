//! The WASI layer on one C API store: the store's hooks, and the executor that host work and
//! guest calls of the store run on.
//!
//! A store gets a layer with its first WASI environment. The layer shares the store, so that
//! the environment's imports can use the engine's async API, and from then on runs every
//! outermost `wasm_func_call` on the store itself: a guest of the store may call a WASI import,
//! which is an async host function.

use super::native::Endpoint;
use crate::wasm_c_api::store::{CallOutcome, StoreHooks, StoreRef};
use std::{
    cell::{Cell, RefCell},
    future::Future,
    rc::{Rc, Weak},
};
use wasix_runtime::LocalFuture;
use wasmer_api::{Function, RuntimeError, SharedStore, Value, WeakSharedStore};

thread_local! {
    /// The layers of this thread's stores. A store stays on the thread that made it.
    static LAYERS: RefCell<Vec<Weak<Layer>>> = const { RefCell::new(Vec::new()) };
}

pub(super) struct Layer {
    /// The store owns its hooks, so the layer must not own the store back.
    store: WeakSharedStore,
    /// The kernel's tasks run on its workers, also between two calls into the store.
    runtime: tokio::runtime::Runtime,
    /// Tasks that stay on the store's thread. They run while [`Layer::run`] does.
    local: tokio::task::LocalSet,
    running: Cell<bool>,
    /// Work that was asked for while the layer was running, for when it no longer is.
    deferred: RefCell<Vec<LocalFuture<'static, ()>>>,
    endpoints: RefCell<Vec<Weak<Endpoint>>>,
}

impl Layer {
    /// The layer of `store`, which is made and installed if the store has none.
    pub(super) fn of(store: &StoreRef) -> Result<Rc<Self>, RuntimeError> {
        let shared = store
            .share()
            .map_err(|busy| RuntimeError::new(busy.to_string()))?;
        let existing = LAYERS.with(|layers| {
            let mut layers = layers.borrow_mut();
            layers.retain(|layer| layer.strong_count() > 0);
            layers
                .iter()
                .filter_map(Weak::upgrade)
                .find(|layer| layer.store.ptr_eq(&shared.downgrade()))
        });
        if let Some(layer) = existing {
            return Ok(layer);
        }
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|error| RuntimeError::new(error.to_string()))?;
        let layer = Rc::new(Self {
            store: shared.downgrade(),
            runtime,
            local: tokio::task::LocalSet::new(),
            running: Cell::new(false),
            deferred: RefCell::default(),
            endpoints: RefCell::default(),
        });
        store.set_hooks(Some(layer.clone()));
        LAYERS.with(|layers| layers.borrow_mut().push(Rc::downgrade(&layer)));
        Ok(layer)
    }

    /// The store, unless it is gone.
    pub(super) fn store(&self) -> Option<SharedStore> {
        self.store.upgrade()
    }

    pub(super) fn register(&self, endpoint: &Rc<Endpoint>) {
        self.endpoints.borrow_mut().push(Rc::downgrade(endpoint));
    }

    /// The environments of the store that are still open.
    fn endpoints(&self) -> Vec<Rc<Endpoint>> {
        let mut endpoints = self.endpoints.borrow_mut();
        endpoints.retain(|endpoint| endpoint.strong_count() > 0);
        endpoints
            .iter()
            .filter_map(Weak::upgrade)
            .filter(|endpoint| endpoint.is_open())
            .collect()
    }

    /// Whether [`Layer::run`] would refuse to run now.
    fn is_busy(&self) -> bool {
        self.running.get() || tokio::runtime::Handle::try_current().is_ok()
    }

    /// Runs `future` to its end on this thread, with the layer's runtime entered.
    ///
    /// Fails while the layer is already running, which a host callback of a guest of the
    /// store finds, and inside an async runtime, where a thread cannot block.
    pub(super) fn run<R>(&self, future: impl Future<Output = R>) -> Result<R, RuntimeError> {
        if tokio::runtime::Handle::try_current().is_ok() {
            return Err(RuntimeError::new(
                "the WASI layer cannot block a thread that runs an async runtime",
            ));
        }
        if self.running.replace(true) {
            return Err(RuntimeError::new(
                "the WASI layer of this store is already running a call",
            ));
        }
        struct Reset<'a>(&'a Cell<bool>);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        let result = {
            let _reset = Reset(&self.running);
            self.runtime.block_on(self.local.run_until(future))
        };
        self.settle();
        Ok(result)
    }

    /// Runs `work` now, or once the call that is running has returned.
    pub(super) fn run_or_defer(&self, work: LocalFuture<'static, ()>) {
        if self.is_busy() {
            self.deferred.borrow_mut().push(work);
        } else {
            // It is not busy, so it runs.
            let _ = self.run(work);
        }
    }

    /// Runs the work that was deferred while the layer was running.
    fn settle(&self) {
        loop {
            let Some(work) = self.deferred.borrow_mut().pop() else {
                return;
            };
            if self.run(work).is_err() {
                return;
            }
        }
    }
}

impl StoreHooks for Layer {
    fn call(&self, store: &StoreRef, function: &Function, params: &[Value]) -> Option<CallOutcome> {
        let shared = store.shared()?;
        let endpoints = self.endpoints();
        // Without a WASI environment no import of the store is the layer's.
        if endpoints.is_empty() {
            return None;
        }
        let call = super::native::call(shared, endpoints, function.clone(), params.to_vec());
        Some(self.run(call).unwrap_or_else(Err))
    }

    fn close(&self, _store: &SharedStore) {
        // Every environment holds a handle to the store, so they are all closed by now.
        self.settle();
    }
}

#[cfg(test)]
mod tests {
    use super::{super::native::NativeWasi, *};
    use crate::wasm_c_api::{engine::wasm_engine_new, store::wasm_store_new};

    fn environment(store: &StoreRef, name: &str) -> anyhow::Result<NativeWasi> {
        NativeWasi::new(store, vec![name.into()], vec![], vec![], false, false)
    }

    /// A store has one layer, and an environment that is deleted leaves its registry.
    #[test]
    fn deleted_environments_leave_the_layers_registry() {
        let engine = wasm_engine_new();
        let store = unsafe { wasm_store_new(Some(&engine)) }.unwrap();
        let live = environment(&store.inner, "live").unwrap();
        let layer = Layer::of(&store.inner).unwrap();
        for _ in 0..16 {
            drop(environment(&store.inner, "gone").unwrap());
        }
        assert!(Rc::ptr_eq(&layer, &Layer::of(&store.inner).unwrap()));
        // The registry is pruned when the open environments are asked for.
        assert_eq!(layer.endpoints().len(), 1);
        assert_eq!(layer.endpoints.borrow().len(), 1);
        drop(live);
        assert!(layer.endpoints().is_empty());
        assert!(layer.endpoints.borrow().is_empty());
    }

    /// The layer blocks its thread while it runs, so it refuses inside an async runtime, where
    /// a thread must not block, and inside its own run. It works again outside.
    #[test]
    fn the_layer_refuses_to_run_where_it_cannot_block() {
        let engine = wasm_engine_new();
        let store = unsafe { wasm_store_new(Some(&engine)) }.unwrap();
        let layer = Layer::of(&store.inner).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let error = runtime.block_on(async { layer.run(async { 7 }).unwrap_err() });
        assert_eq!(
            error.message(),
            "the WASI layer cannot block a thread that runs an async runtime"
        );
        // An environment's bootstrap runs on the layer, so none can be made there either.
        assert!(runtime.block_on(async { environment(&store.inner, "refused").is_err() }));
        assert!(layer.run(async { layer.run(async {}).is_err() }).unwrap());
        assert_eq!(layer.run(async { 7 }).unwrap(), 7);
        drop(environment(&store.inner, "accepted").unwrap());
    }
}
