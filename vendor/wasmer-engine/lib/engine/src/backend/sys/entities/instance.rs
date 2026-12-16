//! Data types, functions and traits for `sys` runtime's `Instance` implementation.

use crate::{
    Extern,
    error::InstantiationError,
    exports::Exports,
    imports::Imports,
    module::Module,
    store::{AsStoreMut, AsStoreRef},
};
use wasmer_vm::{StoreHandle, VMInstance};


#[derive(Clone, PartialEq, Eq)]
/// A WebAssembly `instance` in the `sys` runtime.
pub struct Instance {
    _handle: StoreHandle<VMInstance>,
}

impl From<wasmer_compiler::InstantiationError> for InstantiationError {
    fn from(other: wasmer_compiler::InstantiationError) -> Self {
        match other {
            wasmer_compiler::InstantiationError::Link(e) => Self::Link(e.into()),
            wasmer_compiler::InstantiationError::Start(e) => Self::Start(e.into()),
            wasmer_compiler::InstantiationError::CpuFeature(e) => Self::CpuFeature(e),
            wasmer_compiler::InstantiationError::DifferentCompilers { store, module } => {
                Self::DifferentCompilers { store, module }
            }
        }
    }
}

impl Instance {
    #[allow(clippy::result_large_err)]
    pub(crate) fn new(
        store: &mut impl AsStoreMut,
        module: &Module,
        imports: &Imports,
    ) -> Result<(Self, Exports), InstantiationError> {
        let externs = imports
            .imports_for_module(module)
            .map_err(InstantiationError::Link)?;
        let handle = module.as_sys().instantiate(store, &externs)?;
        let exports = Self::get_exports(store, module, &handle);
        let instance = Self { _handle: handle };

        Ok((instance, exports))
    }

    #[allow(clippy::result_large_err)]
    pub(crate) fn new_by_index(
        store: &mut impl AsStoreMut,
        module: &Module,
        externs: &[Extern],
    ) -> Result<(Self, Exports), InstantiationError> {
        let externs = externs.to_vec();
        let handle = module.as_sys().instantiate(store, &externs)?;
        let exports = Self::get_exports(store, module, &handle);
        let instance = Self { _handle: handle };

        Ok((instance, exports))
    }

    fn get_exports(
        store: &mut impl AsStoreMut,
        module: &Module,
        handle: &StoreHandle<VMInstance>,
    ) -> Exports {
        module
            .exports()
            .map(|export| {
                let name = export.name().to_string();
                let mut store_mut = store.as_store_mut();
                let objects = store_mut.objects_mut().as_sys_mut();
                let export = handle.get_mut(objects).lookup(&name).expect("export");
                let extern_ = Extern::from_vm_extern(store, crate::vm::VMExtern::Sys(export));
                (name, extern_)
            })
            .collect::<Exports>()
    }

    pub(crate) fn handle(&self) -> &StoreHandle<VMInstance> {
        &self._handle
    }

    pub(crate) fn is_from_store(&self, store: &impl AsStoreRef) -> bool {
        self._handle.store_id() == store.as_store_ref().objects().id()
    }

    pub(crate) fn snapshot_mutable_globals(
        &self,
        store: &impl AsStoreRef,
    ) -> Result<(u32, Box<[(u32, wasmer_types::Type, u128)]>), String> {
        let store_ref = store.as_store_ref();
        if self._handle.store_id() != store_ref.objects().id() {
            return Err("Instance does not belong to the provided Store".to_string());
        }
        self._handle
            .get(store_ref.objects().as_sys())
            .snapshot_mutable_globals()
    }

    pub(crate) fn restore_mutable_globals(
        &self,
        store: &mut impl AsStoreMut,
        expected_total_globals: u32,
        entries: &[(u32, wasmer_types::Type, u128)],
    ) -> Result<(), String> {
        let mut store_mut = store.as_store_mut();
        if self._handle.store_id() != store_mut.objects_mut().id() {
            return Err("Instance does not belong to the provided Store".to_string());
        }
        self._handle
            .get_mut(store_mut.objects_mut().as_sys_mut())
            .restore_mutable_globals(expected_total_globals, entries)
    }

    #[allow(clippy::type_complexity)]
    pub(crate) fn snapshot_instance_group(
        store: &impl AsStoreRef,
        instances: &[&crate::Instance],
        tables: &[&crate::Table],
    ) -> Result<
        (
            Box<[(u32, u32)]>,
            Box<[(u32, Box<[(u32, wasmer_types::Type, u128)]>)]>,
            Box<
                [(
                    u32,
                    Box<[(u32, u32)]>,
                    Box<[(u32, u32, wasmer_types::FunctionIndex)]>,
                )],
            >,
        ),
        String,
    > {
        let store_ref = store.as_store_ref();
        let store_id = store_ref.objects().id();

        let mut inst_handles = Vec::with_capacity(instances.len());
        for (ord, inst) in instances.iter().enumerate() {
            let sys_inst = match &inst._inner {
                crate::BackendInstance::Sys(sys_inst) => sys_inst,
                _ => {
                    return Err(format!(
                        "Instance at ordinal {ord} does not belong to the native sys backend"
                    ));
                }
            };
            if sys_inst.handle().store_id() != store_id {
                return Err(format!(
                    "Instance at ordinal {ord} does not belong to the provided Store"
                ));
            }
            inst_handles.push(sys_inst.handle().internal_handle());
        }

        let mut tbl_handles = Vec::with_capacity(tables.len());
        for (t_ord, tbl) in tables.iter().enumerate() {
            let sys_tbl = match &tbl.0 {
                crate::BackendTable::Sys(sys_tbl) => sys_tbl,
                _ => {
                    return Err(format!(
                        "Table at ordinal {t_ord} does not belong to the native sys backend"
                    ));
                }
            };
            if sys_tbl.handle().store_id() != store_id {
                return Err(format!(
                    "Table at ordinal {t_ord} does not belong to the provided Store"
                ));
            }
            tbl_handles.push(sys_tbl.handle().internal_handle());
        }

        store_ref
            .objects()
            .as_sys()
            .snapshot_instance_group(&inst_handles, &tbl_handles)
    }

    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    pub(crate) fn restore_instance_group<'a, TblIter, EntryIter>(
        store: &mut impl AsStoreMut,
        instances: &[&crate::Instance],
        tables: &[&crate::Table],
        expected_instance_counts: &[(u32, u32)],
        instance_globals: &[(u32, &'a [(u32, wasmer_types::Type, u128)])],
        table_snapshots: TblIter,
    ) -> Result<(), String>
    where
        TblIter: IntoIterator<Item = (u32, &'a [(u32, u32)], EntryIter)> + Clone,
        EntryIter: IntoIterator<Item = (u32, u32, wasmer_types::FunctionIndex)> + Clone,
    {
        let mut store_mut = store.as_store_mut();
        let store_id = store_mut.objects_mut().id();

        let mut inst_handles = Vec::with_capacity(instances.len());
        for (ord, inst) in instances.iter().enumerate() {
            let sys_inst = match &inst._inner {
                crate::BackendInstance::Sys(sys_inst) => sys_inst,
                _ => {
                    return Err(format!(
                        "Instance at ordinal {ord} does not belong to the native sys backend"
                    ));
                }
            };
            if sys_inst.handle().store_id() != store_id {
                return Err(format!(
                    "Instance at ordinal {ord} does not belong to the provided Store"
                ));
            }
            inst_handles.push(sys_inst.handle().internal_handle());
        }

        let mut tbl_handles = Vec::with_capacity(tables.len());
        for (t_ord, tbl) in tables.iter().enumerate() {
            let sys_tbl = match &tbl.0 {
                crate::BackendTable::Sys(sys_tbl) => sys_tbl,
                _ => {
                    return Err(format!(
                        "Table at ordinal {t_ord} does not belong to the native sys backend"
                    ));
                }
            };
            if sys_tbl.handle().store_id() != store_id {
                return Err(format!(
                    "Table at ordinal {t_ord} does not belong to the provided Store"
                ));
            }
            tbl_handles.push(sys_tbl.handle().internal_handle());
        }

        store_mut
            .objects_mut()
            .as_sys_mut()
            .restore_instance_group(
                &inst_handles,
                &tbl_handles,
                expected_instance_counts,
                instance_globals,
                table_snapshots,
            )
    }
}


#[cfg(test)]
mod send_test {
    use super::*;

    // Only here to statically ensure that `Instance` is `Send`.
    // Will fail to compile otherwise.
    #[allow(dead_code)]
    fn instance_is_send(inst: Instance) {
        fn is_send(t: impl Send) {
            let _ = t;
        }

        is_send(inst);
    }
}
