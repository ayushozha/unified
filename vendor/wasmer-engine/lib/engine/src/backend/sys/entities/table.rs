//! Data types, functions and traits for `sys` runtime's `Table` implementation.
use crate::{
    BackendTable, ExternRef, Function, TypedFunction, Value, WasmTypeList,
    backend::sys::entities::engine::NativeEngineExt,
    entities::store::{AsStoreMut, AsStoreRef},
    entities::table::{range_end, typed_element},
    error::TableError,
    vm::{VMExtern, VMExternTable},
};
use wasmer_types::TableType;
use wasmer_vm::{StoreHandle, TableElement, Trap, VMTable};

#[derive(Debug, Clone)]
#[cfg_attr(feature = "artifact-size", derive(loupe::MemoryUsage))]
/// A WebAssembly `table` in the `sys` runtime.
pub struct Table {
    handle: StoreHandle<VMTable>,
}

fn validate_table_item_type(
    table_ty: wasmer_types::Type,
    item: &TableElement,
) -> Result<(), TableError> {
    let found = match item {
        TableElement::ExternRef(_) => wasmer_types::Type::ExternRef,
        TableElement::FuncRef(_) => wasmer_types::Type::FuncRef,
    };
    if table_ty == found {
        Ok(())
    } else {
        Err(TableError::TypeMismatch {
            expected: table_ty,
            found,
        })
    }
}

/// The error of a trap that a table raised as its elements were written:
/// the ranges are checked before, so it is not one of being out of bounds.
fn trap_error(trap: Trap) -> TableError {
    match trap {
        Trap::Lib { trap_code, .. } => TableError::Generic(trap_code.message().to_string()),
        trap => TableError::Generic(trap.to_string()),
    }
}

fn set_table_item(
    table: &mut VMTable,
    item_index: u32,
    item: TableElement,
) -> Result<(), TableError> {
    validate_table_item_type(table.ty().ty(), &item)?;
    range_end(item_index, 1, table.size())?;

    table.set(item_index, item).map_err(trap_error)
}

/// The element `val` is in a table of `table_ty` elements.
fn value_to_table_element(
    store: &mut impl AsStoreMut,
    table_ty: wasmer_types::Type,
    val: &Value,
) -> Result<wasmer_vm::TableElement, TableError> {
    if !val.is_from_store(store) {
        return Err(TableError::DifferentStores);
    }
    if !val.is_funcref_usable(store) {
        return Err(TableError::Unsupported(
            crate::entities::function::DYNAMIC_FUNCREF.to_string(),
        ));
    }
    let found = val.ty();
    let item = match val {
        Value::ExternRef(extern_ref) => wasmer_vm::TableElement::ExternRef(
            extern_ref.as_ref().map(|e| e.vm_externref().unwrap_sys()),
        ),
        Value::FuncRef(func_ref) => wasmer_vm::TableElement::FuncRef(
            func_ref.as_ref().map(|f| f.vm_funcref(store).unwrap_sys()),
        ),
        _ => {
            return Err(TableError::TypeMismatch {
                expected: table_ty,
                found,
            });
        }
    };
    validate_table_item_type(table_ty, &item)?;
    Ok(item)
}

fn value_from_table_element(store: &mut impl AsStoreMut, item: wasmer_vm::TableElement) -> Value {
    match item {
        wasmer_vm::TableElement::FuncRef(funcref) => Value::FuncRef(
            funcref
                .map(|f| unsafe { Function::from_vm_funcref(store, crate::vm::VMFuncRef::Sys(f)) }),
        ),
        wasmer_vm::TableElement::ExternRef(extern_ref) => {
            Value::ExternRef(extern_ref.map(|e| unsafe {
                ExternRef::from_vm_externref(store, crate::vm::VMExternRef::Sys(e))
            }))
        }
    }
}

impl Table {
    pub(crate) fn new(
        store: &mut impl AsStoreMut,
        ty: TableType,
        init: Value,
    ) -> Result<Self, TableError> {
        // Keep the owning Value alive through both collection points.
        // A raw element is invisible to the store until the table is installed.
        let item = value_to_table_element(store, ty.ty(), &init)?;
        let mut store = store.as_store_mut();
        // Reclaim any dropped tables before charging the store's table-element budget.
        store.objects_mut().as_sys_mut().reclaim_pending_if_idle();
        // Reserved before the table is created, as creating it allocates its
        // elements.
        store
            .objects_mut()
            .as_sys_mut()
            .reserve_table_elements(ty.minimum())
            .map_err(TableError::Generic)?;
        let tunables = store.engine().tunables();
        let style = tunables.table_style(&ty);
        let mut table = tunables
            .create_host_table(&ty, &style)
            .map_err(TableError::Generic)?;

        let num_elements = table.size();
        for i in 0..num_elements {
            set_table_item(&mut table, i, item.clone())?;
        }

        Ok(Self {
            handle: StoreHandle::new(store.objects_mut().as_sys_mut(), table),
        })
    }

    pub(crate) fn ty(&self, store: &impl AsStoreRef) -> TableType {
        *self
            .handle
            .get(store.as_store_ref().objects().as_sys())
            .ty()
    }

    pub(crate) fn get(&self, store: &mut impl AsStoreMut, index: u32) -> Option<Value> {
        let item = {
            let objects = store.as_store_ref().objects().as_sys();
            let elem = self.handle.get(objects).get(index)?;
            if matches!(elem, TableElement::FuncRef(Some(_))) {
                objects.mark_table_funcrefs_read(self.handle.internal_handle());
            }
            elem
        };
        Some(value_from_table_element(store, item))
    }

    pub(crate) fn get_typed_function<Args, Rets>(
        &self,
        store: &mut impl AsStoreMut,
        index: u32,
    ) -> Result<TypedFunction<Args, Rets>, TableError>
    where
        Args: WasmTypeList,
        Rets: WasmTypeList,
    {
        let element = self.get(store, index);
        typed_element(store, self.ty(store), self.size(store), index, element)
    }

    pub(crate) fn set(
        &self,
        store: &mut impl AsStoreMut,
        index: u32,
        val: Value,
    ) -> Result<(), TableError> {
        let item = value_to_table_element(store, self.ty(store).ty(), &val)?;
        let objects = store.objects_mut().as_sys_mut();
        set_table_item(self.handle.get_mut(objects), index, item)?;
        objects.notify_funcref_table_mutated();
        Ok(())
    }

    pub(crate) fn size(&self, store: &impl AsStoreRef) -> u32 {
        self.handle
            .get(store.as_store_ref().objects().as_sys())
            .size()
    }

    pub(crate) fn grow(
        &self,
        store: &mut impl AsStoreMut,
        delta: u32,
        init: Value,
    ) -> Result<u32, TableError> {
        let item = value_to_table_element(store, self.ty(store).ty(), &init)?;
        let objects = store.objects_mut().as_sys_mut();
        let current = self.handle.get(objects).size();

        objects
            .grow_table(self.handle.internal_handle(), delta, item)
            .ok_or(TableError::CouldNotGrow { current, delta })
    }

    pub(crate) fn fill(
        &self,
        store: &mut impl AsStoreMut,
        dst_index: u32,
        val: Value,
        len: u32,
    ) -> Result<(), TableError> {
        let item = value_to_table_element(store, self.ty(store).ty(), &val)?;
        let objects = store.objects_mut().as_sys_mut();
        let table = self.handle.get_mut(objects);
        let end = range_end(dst_index, len, table.size())?;
        for index in dst_index..end {
            table.set(index, item.clone()).map_err(trap_error)?;
        }
        objects.notify_funcref_table_mutated();
        Ok(())
    }

    pub(crate) fn copy(
        store: &mut impl AsStoreMut,
        dst_table: &Self,
        dst_index: u32,
        src_table: &Self,
        src_index: u32,
        len: u32,
    ) -> Result<(), TableError> {
        if dst_table.handle.store_id() != src_table.handle.store_id() {
            return Err(TableError::DifferentStores);
        }
        range_end(src_index, len, src_table.size(store))?;
        range_end(dst_index, len, dst_table.size(store))?;
        if dst_table.handle.internal_handle() == src_table.handle.internal_handle() {
            let table = dst_table.handle.get_mut(store.objects_mut().as_sys_mut());
            table.copy_within(dst_index, src_index, len)
        } else {
            let (src_table, dst_table) = store.objects_mut().as_sys_mut().get_2_mut(
                src_table.handle.internal_handle(),
                dst_table.handle.internal_handle(),
            );
            VMTable::copy(dst_table, src_table, dst_index, src_index, len)
        }
        .map_err(trap_error)?;
        store
            .objects_mut()
            .as_sys_mut()
            .notify_funcref_table_mutated();
        Ok(())
    }

    pub(crate) fn from_vm_extern(store: &mut impl AsStoreMut, vm_extern: VMExternTable) -> Self {
        Self {
            handle: StoreHandle::retain_internal(
                store.as_store_ref().objects().as_sys(),
                vm_extern.unwrap_sys(),
            ),
        }
    }

    /// Checks whether this `Table` can be used with the given context.
    pub(crate) fn is_from_store(&self, store: &impl AsStoreRef) -> bool {
        self.handle.store_id() == store.as_store_ref().objects().id()
    }

    pub(crate) fn handle(&self) -> &StoreHandle<VMTable> {
        &self.handle
    }

    pub(crate) fn to_vm_extern(&self) -> VMExtern {
        VMExtern::Sys(wasmer_vm::VMExtern::Table(self.handle.internal_handle()))
    }

    pub(crate) fn snapshot_function_table(
        &self,
        store: &impl AsStoreRef,
        instances: &[&crate::Instance],
    ) -> Result<
        (
            u32,
            Box<[(u32, u32)]>,
            Box<[(u32, u32, wasmer_types::FunctionIndex)]>,
        ),
        String,
    > {
        let store_ref = store.as_store_ref();
        let store_id = store_ref.objects().id();
        if self.handle.store_id() != store_id {
            return Err("Table does not belong to the provided Store".to_string());
        }
        let mut handles = Vec::with_capacity(instances.len());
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
            handles.push(sys_inst.handle().internal_handle());
        }
        store_ref
            .objects()
            .as_sys()
            .snapshot_function_table(self.handle.internal_handle(), &handles)
    }

    pub(crate) fn restore_function_table<I>(
        &self,
        store: &mut impl AsStoreMut,
        instances: &[&crate::Instance],
        target_table_size: u32,
        expected_instance_counts: &[(u32, u32)],
        entries: I,
    ) -> Result<(), String>
    where
        I: IntoIterator<Item = (u32, u32, wasmer_types::FunctionIndex)> + Clone,
    {
        let mut store_mut = store.as_store_mut();
        let store_id = store_mut.objects_mut().id();
        if self.handle.store_id() != store_id {
            return Err("Table does not belong to the provided Store".to_string());
        }
        let mut handles = Vec::with_capacity(instances.len());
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
            handles.push(sys_inst.handle().internal_handle());
        }
        store_mut
            .objects_mut()
            .as_sys_mut()
            .restore_function_table(
                self.handle.internal_handle(),
                &handles,
                target_table_size,
                expected_instance_counts,
                entries,
            )
    }
}

impl std::cmp::PartialEq for Table {
    fn eq(&self, other: &Self) -> bool {
        self.handle == other.handle
    }
}

impl std::cmp::Eq for Table {}

impl crate::Table {
    /// Consume [`self`] into [`crate::backend::sys::table::Table`].
    pub fn into_sys(self) -> crate::backend::sys::table::Table {
        match self.0 {
            BackendTable::Sys(s) => s,
            _ => panic!("Not a `sys` table!"),
        }
    }

    /// Convert a reference to [`self`] into a reference [`crate::backend::sys::table::Table`].
    pub fn as_sys(&self) -> &crate::backend::sys::table::Table {
        match &self.0 {
            BackendTable::Sys(s) => s,
            _ => panic!("Not a `sys` table!"),
        }
    }

    /// Convert a mutable reference to [`self`] into a mutable reference [`crate::backend::sys::table::Table`].
    pub fn as_sys_mut(&mut self) -> &mut crate::backend::sys::table::Table {
        match &mut self.0 {
            BackendTable::Sys(s) => s,
            _ => panic!("Not a `sys` table!"),
        }
    }
}

impl crate::BackendTable {
    /// Consume [`self`] into [`crate::backend::sys::table::Table`].
    pub fn into_sys(self) -> crate::backend::sys::table::Table {
        match self {
            Self::Sys(s) => s,
            _ => panic!("Not a `sys` table!"),
        }
    }

    /// Convert a reference to [`self`] into a reference [`crate::backend::sys::table::Table`].
    pub fn as_sys(&self) -> &crate::backend::sys::table::Table {
        match self {
            Self::Sys(s) => s,
            _ => panic!("Not a `sys` table!"),
        }
    }

    /// Convert a mutable reference to [`self`] into a mutable reference [`crate::backend::sys::table::Table`].
    pub fn as_sys_mut(&mut self) -> &mut crate::backend::sys::table::Table {
        match self {
            Self::Sys(s) => s,
            _ => panic!("Not a `sys` table!"),
        }
    }
}
