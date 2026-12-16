use crate::{
    Extern, FunctionTableEntry, FunctionTableSnapshot, SymbolicFuncRef, Table,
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

    /// Constructs a validated [`MutableGlobalsSnapshot`] from its constituent parts.
    pub fn from_parts(
        module_global_count: u32,
        entries: Box<[(u32, wasmer_types::Type, u128)]>,
    ) -> Result<Self, String> {
        let mut prev_idx: Option<u32> = None;
        for &(idx, ty, _) in entries.iter() {
            if idx >= module_global_count {
                return Err(format!(
                    "snapshot global index {idx} out of bounds for module_global_count {module_global_count}"
                ));
            }
            if let Some(prev) = prev_idx
                && idx <= prev
            {
                return Err(format!(
                    "snapshot global indices must be strictly ascending: {idx} after {prev}"
                ));
            }
            prev_idx = Some(idx);
            if !matches!(
                ty,
                wasmer_types::Type::I32
                    | wasmer_types::Type::I64
                    | wasmer_types::Type::F32
                    | wasmer_types::Type::F64
                    | wasmer_types::Type::V128
            ) {
                return Err(format!(
                    "unsupported reference type {ty} in global {idx}"
                ));
            }
        }
        Ok(Self {
            module_global_count,
            entries,
        })
    }
}

/// Atomic, store-independent multi-instance checkpoint (`CHK-04`) capturing an ordered
/// dynamic-linking group `[main_instance, side_1, ..., side_k]` (all per-instance mutable
/// value-typed globals including `GOT.mem`, `GOT.func`, `__tls_base`, and internal non-exported
/// globals) together with zero or more shared `funcref` [`Table`]s (such as `"env"."__indirect_function_table"`).
///
/// Restoration executes in two strict passes inside `wasmer-vm`:
/// - **Pass 1 (All-or-Nothing Validation):** Verifies `Store` ownership, unique handles,
///   `(num_imported_functions, total_functions)` and mutable-global schemas across every
///   [`Instance`], plus table bounds, symbolic `(instance_ordinal, FunctionIndex)` targets,
///   and aggregate `Store` table-element budget across every [`Table`] before modifying a single byte.
/// - **Pass 2 (Atomic Commit):** Restores all `1 + k` instance global sets and resizes/truncates
///   and re-binds all shared `funcref` tables (supporting both post-snapshot `dlopen` unwind
///   and cross-[`crate::Store`] multi-instance group forking).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstanceGroupSnapshot {
    instance_function_counts: Box<[(u32, u32)]>,
    instance_globals: Box<[MutableGlobalsSnapshot]>,
    tables: Box<[FunctionTableSnapshot]>,
}

impl InstanceGroupSnapshot {
    /// Atomically captures a multi-instance checkpoint across `instances` (`[&main, &side_1, ...]`)
    /// and shared `funcref` `tables` (`[&indirect_function_table, ...]`) inside `store`.
    pub fn capture(
        store: &impl AsStoreRef,
        instances: &[&Instance],
        tables: &[&Table],
    ) -> Result<Self, String> {
        match &store.as_store_ref().inner.store {
            #[cfg(feature = "sys")]
            crate::BackendStore::Sys(_) => {
                let (instance_function_counts, raw_globals, raw_tables) =
                    crate::backend::sys::instance::Instance::snapshot_instance_group(
                        store, instances, tables,
                    )?;
                let instance_globals = raw_globals
                    .into_vec()
                    .into_iter()
                    .map(|(module_global_count, entries)| MutableGlobalsSnapshot {
                        module_global_count,
                        entries,
                    })
                    .collect::<Vec<_>>()
                    .into_boxed_slice();
                let tables_snaps = raw_tables
                    .into_vec()
                    .into_iter()
                    .map(|(table_size, tbl_counts, raw_entries)| {
                        let entries = raw_entries
                            .into_vec()
                            .into_iter()
                            .map(|(slot_index, instance_ordinal, function_index)| {
                                FunctionTableEntry {
                                    slot_index,
                                    target: SymbolicFuncRef {
                                        instance_ordinal,
                                        function_index,
                                    },
                                }
                            })
                            .collect::<Vec<_>>()
                            .into_boxed_slice();
                        FunctionTableSnapshot::from_parts(table_size, tbl_counts, entries)
                    })
                    .collect::<Result<Vec<_>, _>>()?
                    .into_boxed_slice();
                Ok(Self {
                    instance_function_counts,
                    instance_globals,
                    tables: tables_snaps,
                })
            }
            _ => Err(
                "InstanceGroupSnapshot::capture is currently supported on the native sys backend"
                    .to_string(),
            ),
        }
    }

    /// Constructs a validated [`InstanceGroupSnapshot`] from its constituent parts.
    pub fn from_parts(
        instance_function_counts: Box<[(u32, u32)]>,
        instance_globals: Box<[MutableGlobalsSnapshot]>,
        tables: Box<[FunctionTableSnapshot]>,
    ) -> Result<Self, String> {
        if instance_function_counts.is_empty() {
            return Err("instance group must contain at least one Instance".to_string());
        }
        if instance_function_counts.len() != instance_globals.len() {
            return Err(format!(
                "instance_function_counts length ({}) does not match instance_globals length ({})",
                instance_function_counts.len(),
                instance_globals.len()
            ));
        }
        for (t_ord, tbl) in tables.iter().enumerate() {
            if tbl.instance_function_counts() != &*instance_function_counts {
                return Err(format!(
                    "table ordinal {t_ord} instance_function_counts mismatch with group"
                ));
            }
        }
        Ok(Self {
            instance_function_counts,
            instance_globals,
            tables,
        })
    }

    /// Atomically validates and restores all per-instance mutable globals and shared `funcref`
    /// tables onto `instances` and `tables` inside `store`.
    ///
    /// Guarantees all-or-nothing atomicity: if any [`Instance`] or [`Table`] fails validation,
    /// zero bytes are modified across any instance or table.
    pub fn restore(
        &self,
        store: &mut impl AsStoreMut,
        instances: &[&Instance],
        tables: &[&Table],
    ) -> Result<(), String> {
        match &store.as_store_mut().inner.store {
            #[cfg(feature = "sys")]
            crate::BackendStore::Sys(_) => {
                let global_views: Vec<(u32, &[(u32, wasmer_types::Type, u128)])> = self
                    .instance_globals
                    .iter()
                    .map(|g| (g.module_global_count, g.entries()))
                    .collect();
                let table_views = self.tables.iter().map(|t| {
                    (
                        t.table_size(),
                        t.instance_function_counts(),
                        t.entries().iter().map(|e| {
                            (
                                e.slot_index,
                                e.target.instance_ordinal,
                                e.target.function_index,
                            )
                        }),
                    )
                });
                crate::backend::sys::instance::Instance::restore_instance_group(
                    store,
                    instances,
                    tables,
                    &self.instance_function_counts,
                    &global_views,
                    table_views,
                )
            }
            _ => Err(
                "InstanceGroupSnapshot::restore is currently supported on the native sys backend"
                    .to_string(),
            ),
        }
    }

    /// Atomically restores this `1 + k`-instance checkpoint onto the prefix
    /// `loaded_instances[..self.instance_count()]` and `tables`, and detaches/drops any
    /// post-snapshot `dlopen`ed side-module [`Instance`]s (`loaded_instances[self.instance_count()..]`),
    /// returning the number of unwound post-snapshot instances.
    ///
    /// If validation fails for any reason, `loaded_instances` and all VM state remain untouched.
    pub fn restore_and_unwind_extra(
        &self,
        store: &mut impl AsStoreMut,
        loaded_instances: &mut Vec<Instance>,
        tables: &[&Table],
    ) -> Result<usize, String> {
        let keep = self.instance_count();
        if loaded_instances.len() < keep {
            return Err(format!(
                "loaded_instances length ({}) is smaller than snapshot instance count ({keep})",
                loaded_instances.len()
            ));
        }
        {
            let prefix_refs: Vec<&Instance> = loaded_instances[..keep].iter().collect();
            self.restore(store, &prefix_refs, tables)?;
        }
        let unwound = loaded_instances.len() - keep;
        loaded_instances.truncate(keep);
        Ok(unwound)
    }

    /// Number of [`Instance`]s (`1 + k`) captured in this multi-instance group.
    pub fn instance_count(&self) -> usize {
        self.instance_globals.len()
    }

    /// Number of shared `funcref` [`Table`]s captured in this multi-instance group.
    pub fn table_count(&self) -> usize {
        self.tables.len()
    }

    /// Per-ordinal `(num_imported_functions, total_functions)` shape signatures.
    pub fn instance_function_counts(&self) -> &[(u32, u32)] {
        &self.instance_function_counts
    }

    /// Per-ordinal [`MutableGlobalsSnapshot`]s across `[main, side_1, ..., side_k]`.
    pub fn instance_globals(&self) -> &[MutableGlobalsSnapshot] {
        &self.instance_globals
    }

    /// Captured [`FunctionTableSnapshot`]s across the group's shared `funcref` tables.
    pub fn tables(&self) -> &[FunctionTableSnapshot] {
        &self.tables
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

    /// Checks whether this [`Instance`] belongs to `store`.
    pub fn is_from_store(&self, store: &impl AsStoreRef) -> bool {
        match (&self._inner, &store.as_store_ref().inner.store) {
            #[cfg(feature = "sys")]
            (BackendInstance::Sys(inst), crate::BackendStore::Sys(_)) => inst.is_from_store(store),
            #[cfg(feature = "v8")]
            (BackendInstance::V8(inst), crate::BackendStore::V8(_)) => inst.is_from_store(store),
            #[cfg(feature = "js")]
            (BackendInstance::Js(_), crate::BackendStore::Js(_)) => true,
            _ => false,
        }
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
