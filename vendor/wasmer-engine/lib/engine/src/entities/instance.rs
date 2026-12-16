use crate::{
    Extern,
    error::InstantiationError,
    exports::FrozenExports,
    imports::Imports,
    macros::backend::gen_rt_ty,
    module::Module,
    store::{AsStoreMut, AsStoreRef},
};

/// Portable snapshot of all mutable value-typed globals (imported and non-exported internal
/// local globals) belonging to an [`Instance`].
///
/// Can be restored either in-place (rewinding the same [`Instance`]) or across a freshly
/// instantiated [`Instance`] of the same [`Module`] (even on another [`crate::Store`] or thread)
/// without modifying or binary-patching the guest `.wasm` module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MutableGlobalsSnapshot {
    module_global_count: u32,
    entries: Box<[(u32, wasmer_types::Type, u128)]>,
}

impl MutableGlobalsSnapshot {
    /// Number of mutable globals captured in this snapshot.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when the module had zero mutable globals.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Total declared globals (immutable + mutable) in the originating module.
    pub fn module_global_count(&self) -> u32 {
        self.module_global_count
    }

    /// Raw `(global_index, value_type, raw_u128)` entries captured in module index order.
    pub fn entries(&self) -> &[(u32, wasmer_types::Type, u128)] {
        &self.entries
    }
}

/// A WebAssembly Instance is a stateful, executable
/// instance of a WebAssembly [`Module`].
///
/// Instance objects contain all the exported WebAssembly
/// functions, memories, tables and globals that allow
/// interacting with WebAssembly.
///
/// Spec: <https://webassembly.github.io/spec/core/exec/runtime.html#module-instances>
#[derive(Clone, PartialEq, Eq)]
pub struct Instance {
    pub(crate) _inner: BackendInstance,
    pub(crate) module: Module,
    /// The exports for an instance.
    pub exports: FrozenExports,
}

impl Instance {
    /// Creates a new `Instance` from a WebAssembly [`Module`] and a
    /// set of imports using [`Imports`] or the [`imports!`] macro helper.
    ///
    /// [`imports!`]: crate::imports!
    /// [`Imports!`]: crate::Imports!
    ///
    /// ```
    /// # use wasmer_engine::{imports, Store, Module, Global, Value, Instance};
    /// # use wasmer_engine::FunctionEnv;
    /// # fn main() -> anyhow::Result<()> {
    /// let mut store = Store::default();
    /// let env = FunctionEnv::new(&mut store, ());
    /// let module = Module::new(&store, "(module)")?;
    /// let imports = imports!{
    ///   "host" => {
    ///     "var" => Global::new(&mut store, Value::I32(2))?
    ///   }
    /// };
    /// let instance = Instance::new(&mut store, &module, &imports)?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// ## Errors
    ///
    /// The function can return [`InstantiationError`]s.
    ///
    /// Those are, as defined by the spec:
    ///  * Link errors that happen when plugging the imports into the instance
    ///  * Runtime errors that happen when running the module `start` function.
    #[allow(clippy::result_large_err)]
    pub fn new(
        store: &mut impl AsStoreMut,
        module: &Module,
        imports: &Imports,
    ) -> Result<Self, InstantiationError> {
        let (_inner, exports) = match &store.as_store_mut().inner.store {
            #[cfg(feature = "sys")]
            crate::BackendStore::Sys(_) => {
                let (i, e) = crate::backend::sys::instance::Instance::new(store, module, imports)?;
                (crate::BackendInstance::Sys(i), e)
            }
            #[cfg(feature = "v8")]
            crate::BackendStore::V8(_) => {
                let (i, e) = crate::backend::v8::instance::Instance::new(store, module, imports)?;
                (crate::BackendInstance::V8(i), e)
            }
            #[cfg(feature = "js")]
            crate::BackendStore::Js(_) => {
                let (i, e) = crate::backend::js::instance::Instance::new(store, module, imports)?;
                (crate::BackendInstance::Js(i), e)
            }
        };

        Ok(Self {
            _inner,
            module: module.clone(),
            exports: exports.into(),
        })
    }

    /// Creates a new `Instance` from a WebAssembly [`Module`] and a
    /// vector of imports.
    ///
    /// ## Errors
    ///
    /// The function can return [`InstantiationError`]s.
    ///
    /// Those are, as defined by the spec:
    ///  * Link errors that happen when plugging the imports into the instance
    ///  * Runtime errors that happen when running the module `start` function.
    #[allow(clippy::result_large_err)]
    pub fn new_by_index(
        store: &mut impl AsStoreMut,
        module: &Module,
        externs: &[Extern],
    ) -> Result<Self, InstantiationError> {
        let (_inner, exports) = match &store.as_store_mut().inner.store {
            #[cfg(feature = "sys")]
            crate::BackendStore::Sys(_) => {
                let (i, e) =
                    crate::backend::sys::instance::Instance::new_by_index(store, module, externs)?;
                (crate::BackendInstance::Sys(i), e)
            }
            #[cfg(feature = "v8")]
            crate::BackendStore::V8(_) => {
                let (i, e) =
                    crate::backend::v8::instance::Instance::new_by_index(store, module, externs)?;
                (crate::BackendInstance::V8(i), e)
            }
            #[cfg(feature = "js")]
            crate::BackendStore::Js(_) => {
                let (i, e) =
                    crate::backend::js::instance::Instance::new_by_index(store, module, externs)?;
                (crate::BackendInstance::Js(i), e)
            }
        };

        Ok(Self {
            _inner,
            module: module.clone(),
            exports: exports.into(),
        })
    }

    /// Gets the [`Module`] associated with this instance.
    pub fn module(&self) -> &Module {
        &self.module
    }

    /// Captures all mutable value-typed globals (`i32`, `i64`, `f32`, `f64`, `v128`) of this
    /// instance—including non-exported internal Wasm globals such as `mimalloc` TLS heap pointers—
    /// without requiring binary modifications to the guest `.wasm` module.
    pub fn snapshot_mutable_globals(
        &self,
        store: &impl AsStoreRef,
    ) -> Result<MutableGlobalsSnapshot, String> {
        match &self._inner {
            #[cfg(feature = "sys")]
            BackendInstance::Sys(inst) => {
                let (module_global_count, entries) = inst.snapshot_mutable_globals(store)?;
                Ok(MutableGlobalsSnapshot {
                    module_global_count,
                    entries,
                })
            }
            _ => Err(
                "snapshot_mutable_globals is currently supported on the native sys backend"
                    .to_string(),
            ),
        }
    }

    /// Atomically validates and restores a [`MutableGlobalsSnapshot`] onto this instance,
    /// supporting both in-place execution rewind and cross-instance CoW world duplication.
    pub fn restore_mutable_globals(
        &self,
        store: &mut impl AsStoreMut,
        snapshot: &MutableGlobalsSnapshot,
    ) -> Result<(), String> {
        match &self._inner {
            #[cfg(feature = "sys")]
            BackendInstance::Sys(inst) => inst.restore_mutable_globals(
                store,
                snapshot.module_global_count,
                &snapshot.entries,
            ),
            _ => Err(
                "restore_mutable_globals is currently supported on the native sys backend"
                    .to_string(),
            ),
        }
    }
}

impl std::fmt::Debug for Instance {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("Instance")
            .field("exports", &self.exports)
            .finish()
    }
}

// An enumeration of all the possible instances kind supported by the runtimes.
gen_rt_ty! {
    #[derive(Clone, PartialEq, Eq)]
    pub(crate) BackendInstance(entities::instance::Instance);
}
