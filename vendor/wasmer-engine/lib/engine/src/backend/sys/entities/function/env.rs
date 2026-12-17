use std::{any::Any, borrow::Cow, fmt::Debug, marker::PhantomData};

use crate::{
    StoreMut,
    store::{AsStoreMut, AsStoreRef, StoreRef},
};

use wasmer_vm::{StoreHandle, VMFunctionEnvironment};

#[derive(Debug)]
#[repr(transparent)]
/// An opaque reference to a function environment.
/// The function environment data is owned by the `Store`.
pub struct FunctionEnv<T> {
    pub(crate) handle: StoreHandle<VMFunctionEnvironment>,
    marker: PhantomData<T>,
}

impl<T: Any + Send + 'static + Sized> FunctionEnv<T> {
    /// Make a new FunctionEnv
    pub fn new(store: &mut impl AsStoreMut, value: T) -> Self {
        Self {
            handle: StoreHandle::new(
                store.as_store_mut().objects_mut().as_sys_mut(),
                VMFunctionEnvironment::new(value),
            ),
            marker: PhantomData,
        }
    }

    #[allow(dead_code)] // This function is only used in js
    pub(crate) fn from_handle(handle: StoreHandle<VMFunctionEnvironment>) -> Self {
        Self {
            handle,
            marker: PhantomData,
        }
    }

    /// Convert it into a `FunctionEnvMut`
    pub fn into_mut(self, store: &mut impl AsStoreMut) -> FunctionEnvMut<'_, T> {
        FunctionEnvMut {
            store_mut: store.as_store_mut(),
            func_env: Cow::Owned(self),
        }
    }
}

impl<T: Any + 'static + Sized> FunctionEnv<T> {
    /// Get the data as reference
    ///
    /// This needs a mutable store view, because a [`StoreRef`] can coexist with
    /// the `&mut T` returned by [`FunctionEnvMut::data_and_store`].
    pub fn as_ref<'a>(&self, store: &'a impl AsStoreMut) -> &'a T {
        self.handle
            .get(store.as_store_ref().host_state_objects().as_sys())
            .downcast_ref::<T>()
            .unwrap()
    }

    /// Get the data as mutable
    pub fn as_mut<'a>(&self, store: &'a mut impl AsStoreMut) -> &'a mut T {
        self.handle
            .get_mut(store.objects_mut().as_sys_mut())
            .downcast_mut::<T>()
            .unwrap()
    }
}

impl<T> crate::FunctionEnv<T> {
    /// Consume self into [`crate::backend::sys::function::FunctionEnv`].
    pub fn into_sys(self) -> FunctionEnv<T> {
        match self.0 {
            crate::BackendFunctionEnv::Sys(s) => s,
            _ => panic!("Not a `sys` function env!"),
        }
    }

    /// Convert a reference to self into a reference to [`crate::backend::sys::function::FunctionEnv`].
    pub fn as_sys(&self) -> &FunctionEnv<T> {
        match self.0 {
            crate::BackendFunctionEnv::Sys(ref s) => s,
            _ => panic!("Not a `sys` function env!"),
        }
    }

    /// Convert a mutable reference to self into a mutable reference [`crate::backend::sys::function::FunctionEnv`].
    pub fn as_sys_mut(&mut self) -> &mut FunctionEnv<T> {
        match self.0 {
            crate::BackendFunctionEnv::Sys(ref mut s) => s,
            _ => panic!("Not a `sys` function env!"),
        }
    }
}

impl<T> PartialEq for FunctionEnv<T> {
    fn eq(&self, other: &Self) -> bool {
        self.handle == other.handle
    }
}

impl<T> Eq for FunctionEnv<T> {}

impl<T> std::hash::Hash for FunctionEnv<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.handle.hash(state);
        self.marker.hash(state);
    }
}

impl<T> Clone for FunctionEnv<T> {
    fn clone(&self) -> Self {
        Self {
            handle: self.handle.clone(),
            marker: self.marker,
        }
    }
}

/// A temporary handle to a [`FunctionEnv`].
pub struct FunctionEnvMut<'a, T: 'a> {
    pub(crate) store_mut: StoreMut<'a>,
    // The caller owns the environment for a synchronous host call.
    // Consuming a handle or handing it off asynchronously needs a real lease.
    pub(crate) func_env: Cow<'a, FunctionEnv<T>>,
}

impl<T> Debug for FunctionEnvMut<'_, T>
where
    T: Send + Debug + 'static,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        FunctionEnv::as_ref(&self.func_env, &self.store_mut).fmt(f)
    }
}

impl<T: Send + 'static> FunctionEnvMut<'_, T> {
    /// Returns a reference to the host state in this function environment.
    pub fn data(&self) -> &T {
        FunctionEnv::as_ref(&self.func_env, &self.store_mut)
    }

    /// Returns a mutable- reference to the host state in this function environment.
    pub fn data_mut(&mut self) -> &mut T {
        FunctionEnv::as_mut(&self.func_env, &mut self.store_mut)
    }

    /// A handle returned to the host can outlive this view.
    pub fn as_ref(&self) -> FunctionEnv<T> {
        FunctionEnv::clone(&self.func_env)
    }

    /// Borrows a new mutable reference
    pub fn as_mut(&mut self) -> FunctionEnvMut<'_, T> {
        FunctionEnvMut {
            store_mut: self.store_mut.as_store_mut(),
            func_env: Cow::Borrowed(&self.func_env),
        }
    }

    /// Borrows the host state mutably and the rest of the store immutably.
    pub fn data_and_store(&mut self) -> (&mut T, StoreRef<'_>) {
        let data = FunctionEnv::as_mut(&self.func_env, &mut self.store_mut) as *mut T;
        // SAFETY: the host state lives in its own heap allocation in the
        // store. A `StoreRef` cannot reach it, because `FunctionEnv::as_ref`
        // requires a mutable store view.
        let data = unsafe { &mut *data };
        (data, self.store_mut.as_store_ref().view_only())
    }
}

impl<T> AsStoreRef for FunctionEnvMut<'_, T> {
    fn as_store_ref(&self) -> StoreRef<'_> {
        self.store_mut.as_store_ref()
    }
}

impl<T> AsStoreMut for FunctionEnvMut<'_, T> {
    fn as_store_mut(&mut self) -> StoreMut<'_> {
        self.store_mut.as_store_mut()
    }

    fn objects_mut(&mut self) -> &mut crate::StoreObjects {
        self.store_mut.objects_mut()
    }
}

impl<'a, T> From<FunctionEnvMut<'a, T>> for crate::FunctionEnvMut<'a, T> {
    fn from(value: FunctionEnvMut<'a, T>) -> Self {
        crate::FunctionEnvMut(crate::BackendFunctionEnvMut::Sys(value))
    }
}

impl<T> From<FunctionEnv<T>> for crate::FunctionEnv<T> {
    fn from(value: FunctionEnv<T>) -> Self {
        Self(crate::BackendFunctionEnv::Sys(value))
    }
}

#[cfg(all(test, feature = "cranelift", not(feature = "v8-default")))]
mod tests {
    use crate::{BackendFunctionEnvMut, Function, FunctionEnv, FunctionEnvMut, Store, Type, Value};
    use std::borrow::Cow;

    fn borrowed(ctx: &FunctionEnvMut<'_, i32>) -> bool {
        match &ctx.0 {
            BackendFunctionEnvMut::Sys(view) => matches!(view.func_env, Cow::Borrowed(_)),
            _ => false,
        }
    }

    #[test]
    fn synchronous_views_and_reborrows_borrow_the_owner() {
        let mut store = Store::default();
        let state = FunctionEnv::new(&mut store, 3i32);
        let typed =
            Function::new_typed_with_env(&mut store, &state, |mut env: FunctionEnvMut<'_, i32>| {
                i32::from(borrowed(&env) && borrowed(&env.as_mut()))
            });
        let dynamic =
            Function::new_with_env(&mut store, &state, ([], [Type::I32]), |mut env, _| {
                Ok(vec![Value::I32(i32::from(
                    borrowed(&env) && borrowed(&env.as_mut()),
                ))])
            });
        for callback in [typed, dynamic] {
            assert_eq!(callback.call(&mut store, &[]).unwrap()[0].unwrap_i32(), 1);
        }
        let mut taken = state.into_mut(&mut store);
        assert!(!borrowed(&taken));
        assert!(borrowed(&taken.as_mut()));
    }
}
