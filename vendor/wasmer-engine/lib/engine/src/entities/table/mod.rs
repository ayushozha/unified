use wasmer_types::{FunctionIndex, TableType};

pub(crate) mod inner;
pub(crate) use inner::*;

use crate::{
    AsStoreMut, AsStoreRef, ExportError, Exportable, Extern, Instance, TypedFunction, Value,
    WasmTypeList,
    error::TableError,
    vm::{VMExtern, VMExternTable},
};

/// Portable symbolic reference to a WebAssembly or imported function owned by a
/// specific [`Instance`] ordinal within a multi-instance checkpoint group (`CHK-03`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SymbolicFuncRef {
    /// Zero-based index into the `&[&Instance]` slice passed at snapshot and restore time.
    pub instance_ordinal: u32,
    /// Module-level [`FunctionIndex`] (covering both imported and locally defined functions)
    /// within `instances[instance_ordinal]`.
    pub function_index: FunctionIndex,
}

/// Non-null function slot binding recorded inside a [`FunctionTableSnapshot`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FunctionTableEntry {
    /// Element index inside the table (`0..snapshot.table_size()`).
    pub slot_index: u32,
    /// Portable symbolic `(instance_ordinal, FunctionIndex)` target bound at `slot_index`.
    pub target: SymbolicFuncRef,
}

/// Memory-safe, store-independent snapshot of a WebAssembly `funcref` [`Table`] across
/// one or more dynamically linked [`Instance`]s (`CHK-03`).
///
/// Raw `VMFuncRef` pointers inside `VMTable` point directly into a specific `Instance`'s
/// `funcrefs` buffer (or a `Store`'s host function allocation) and cannot be copied across
/// `Instance`s or `Store`s without creating dangling pointers. `FunctionTableSnapshot`
/// encodes every non-null `funcref` slot symbolically as `(instance_ordinal, FunctionIndex)`
/// alongside the exact runtime table length (`table_size`) so dynamically grown tables
/// (such as `dlopen` growing `__indirect_function_table`) can be safely rewound in-place
/// or forked onto a fresh `&[&Instance]` group in another [`crate::Store`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionTableSnapshot {
    table_size: u32,
    instance_function_counts: Box<[(u32, u32)]>,
    entries: Box<[FunctionTableEntry]>,
}

impl FunctionTableSnapshot {
    /// Constructs a validated [`FunctionTableSnapshot`] from its constituent parts.
    ///
    /// Returns `Err` if any `slot_index >= table_size`, if `entries` are not strictly
    /// ascending by `slot_index`, or if any `target` references an out-of-bounds
    /// `instance_ordinal` or `function_index`.
    pub fn from_parts(
        table_size: u32,
        instance_function_counts: Box<[(u32, u32)]>,
        entries: Box<[FunctionTableEntry]>,
    ) -> Result<Self, String> {
        let mut prev_slot: Option<u32> = None;
        for entry in entries.iter() {
            if entry.slot_index >= table_size {
                return Err(format!(
                    "snapshot table slot {} out of bounds for table size {table_size}",
                    entry.slot_index
                ));
            }
            if let Some(prev) = prev_slot
                && entry.slot_index <= prev
            {
                return Err(format!(
                    "snapshot table slots must be strictly ascending: {} after {prev}",
                    entry.slot_index
                ));
            }
            prev_slot = Some(entry.slot_index);
            let ord_usize = usize::try_from(entry.target.instance_ordinal)
                .map_err(|_| "instance ordinal exceeds usize".to_string())?;
            let Some(&(_, total_funcs)) = instance_function_counts.get(ord_usize) else {
                return Err(format!(
                    "snapshot entry at slot {} references out-of-bounds instance ordinal {}",
                    entry.slot_index, entry.target.instance_ordinal
                ));
            };
            if entry.target.function_index.as_u32() >= total_funcs {
                return Err(format!(
                    "snapshot entry at slot {} references out-of-bounds function index {} on instance ordinal {} (total {total_funcs})",
                    entry.slot_index,
                    entry.target.function_index.as_u32(),
                    entry.target.instance_ordinal
                ));
            }
        }
        Ok(Self {
            table_size,
            instance_function_counts,
            entries,
        })
    }

    /// Runtime table length (`table.size()`) captured at snapshot time, including any
    /// `table.grow` expansions performed by guest code or `dlopen`.
    pub fn table_size(&self) -> u32 {
        self.table_size
    }

    /// Number of non-null `funcref` entries captured in this snapshot.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when every slot in `0..self.table_size()` was `FuncRef(None)`.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Number of [`Instance`]s in the ordered `&[&Instance]` group used at snapshot time.
    pub fn instance_count(&self) -> usize {
        self.instance_function_counts.len()
    }

    /// Expected `(num_imported_functions, total_functions)` signature for each instance ordinal.
    pub fn instance_function_counts(&self) -> &[(u32, u32)] {
        &self.instance_function_counts
    }

    /// Sorted slice of non-null `(slot_index, SymbolicFuncRef)` bindings in the table.
    pub fn entries(&self) -> &[FunctionTableEntry] {
        &self.entries
    }
}

/// A WebAssembly `table` instance.
///
/// The `Table` struct is an array-like structure representing a WebAssembly Table,
/// which stores function references.
///
/// A table created by the host or in WebAssembly code will be accessible and
/// mutable from both host and WebAssembly.
///
/// Spec: <https://webassembly.github.io/spec/core/exec/runtime.html#table-instances>
#[derive(Debug, Clone, PartialEq, Eq, derive_more::From)]
#[cfg_attr(feature = "artifact-size", derive(loupe::MemoryUsage))]
pub struct Table(pub(crate) BackendTable);

impl Table {
    /// Creates a new table with the provided [`TableType`] definition.
    ///
    /// All the elements in the table will be set to the `init` value.
    ///
    /// This function will construct the table using the store `BaseTunables`.
    pub fn new(
        store: &mut impl AsStoreMut,
        ty: TableType,
        init: Value,
    ) -> Result<Self, TableError> {
        BackendTable::new(store, ty, init).map(Self)
    }

    /// Returns the [`TableType`] of the table.
    pub fn ty(&self, store: &impl AsStoreRef) -> TableType {
        self.0.ty(store)
    }

    /// Retrieves an element of the table at the provided `index`.
    pub fn get(&self, store: &mut impl AsStoreMut, index: u32) -> Option<Value> {
        self.0.get(store, index)
    }

    /// Retrieves the function at the provided `index` as a [`TypedFunction`].
    ///
    /// # Errors
    ///
    /// Returns [`TableError::OutOfBounds`] if `index` is out of bounds,
    /// [`TableError::NullElement`] if the element is null,
    /// [`TableError::TypeMismatch`] if the table does not hold functions, and
    /// [`TableError::FunctionType`] if the signature of the function is not
    /// the one `Args` and `Rets` give, as
    /// [`Function::typed`](crate::Function::typed) does.
    ///
    /// On the `js` backend it is also an error, [`TableError::Unsupported`],
    /// if Wasmer does not know the signature of the function. JavaScript does
    /// not tell the signature of a
    /// WebAssembly function, so Wasmer only knows it for an export of an
    /// instance and, with the `wasm-types-polyfill` feature, for a function
    /// that an active element segment put in the table: not for one that a
    /// guest stored there as it ran. [`Table::get`] gives such a function as
    /// a `() -> ()` one, whatever it takes and returns. This method does not:
    /// the `TypedFunction<(), ()>` it returns is a function known to take and
    /// return nothing.
    ///
    /// # Example
    ///
    /// ```
    /// # use wasmer_engine::{Instance, Module, Store, TypedFunction, imports};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let mut store = Store::default();
    /// let module = Module::new(&store, r#"(module
    ///   (table (export "table") 2 funcref)
    ///   (func $double (param i32) (result i32) (i32.mul (local.get 0) (i32.const 2)))
    ///   (elem (i32.const 0) $double))"#)?;
    /// let instance = Instance::new(&mut store, &module, &imports! {})?;
    /// let table = instance.exports.get_table("table")?;
    ///
    /// let double: TypedFunction<i32, i32> = table.get_typed_function(&mut store, 0)?;
    /// assert_eq!(double.call(&mut store, 21)?, 42);
    ///
    /// // Another signature than the function's.
    /// assert!(table.get_typed_function::<(), ()>(&mut store, 0).is_err());
    /// // A null element, and an index outside the table.
    /// assert!(table.get_typed_function::<i32, i32>(&mut store, 1).is_err());
    /// assert!(table.get_typed_function::<i32, i32>(&mut store, 2).is_err());
    /// # Ok(())
    /// # }
    /// ```
    pub fn get_typed_function<Args, Rets>(
        &self,
        store: &mut impl AsStoreMut,
        index: u32,
    ) -> Result<TypedFunction<Args, Rets>, TableError>
    where
        Args: WasmTypeList,
        Rets: WasmTypeList,
    {
        self.0.get_typed_function(store, index)
    }

    /// Sets an element `val` in the Table at the provided `index`.
    pub fn set(
        &self,
        store: &mut impl AsStoreMut,
        index: u32,
        val: Value,
    ) -> Result<(), TableError> {
        self.0.set(store, index, val)
    }

    /// Retrieves the size of the `Table` (in elements)
    pub fn size(&self, store: &impl AsStoreRef) -> u32 {
        self.0.size(store)
    }

    /// Grows the size of the `Table` by `delta`, initializing
    /// the elements with the provided `init` value.
    ///
    /// It returns the previous size of the `Table` in case is able
    /// to grow the Table successfully.
    ///
    /// # Errors
    ///
    /// Returns an error if the `delta` is out of bounds for the table.
    pub fn grow(
        &self,
        store: &mut impl AsStoreMut,
        delta: u32,
        init: Value,
    ) -> Result<u32, TableError> {
        self.0.grow(store, delta, init)
    }

    /// Sets the `len` elements of the table starting at `dst_index` to `val`,
    /// as the `table.fill` instruction does.
    ///
    /// # Errors
    ///
    /// Returns an error if the range is out of bounds of the table, in which
    /// case no element is set, and if `val` is not a value the table can
    /// hold, as [`Table::set`] does.
    ///
    /// # Example
    ///
    /// ```
    /// # use wasmer_engine::{Function, Store, Table, TableType, Type, Value};
    /// # let mut store = Store::default();
    /// let ty = TableType::new(Type::FuncRef, 4, None);
    /// let table = Table::new(&mut store, ty, Value::FuncRef(None)).unwrap();
    /// let f = Function::new_typed(&mut store, || {});
    ///
    /// table.fill(&mut store, 1, Value::FuncRef(Some(f)), 2).unwrap();
    ///
    /// let is_set = |index| matches!(table.get(&mut store, index), Some(Value::FuncRef(Some(_))));
    /// assert_eq!([0, 1, 2, 3].map(is_set), [false, true, true, false]);
    ///
    /// // A range that ends after the table.
    /// assert!(table.fill(&mut store, 3, Value::FuncRef(None), 2).is_err());
    /// ```
    pub fn fill(
        &self,
        store: &mut impl AsStoreMut,
        dst_index: u32,
        val: Value,
        len: u32,
    ) -> Result<(), TableError> {
        self.0.fill(store, dst_index, val, len)
    }

    /// Copies the `len` elements of `src_table` starting at `src_index`
    /// to the destination table `dst_table` at index `dst_index`.
    ///
    /// # Errors
    ///
    /// Returns an error if the range is out of bounds of either the source or
    /// destination tables.
    pub fn copy(
        store: &mut impl AsStoreMut,
        dst_table: &Self,
        dst_index: u32,
        src_table: &Self,
        src_index: u32,
        len: u32,
    ) -> Result<(), TableError> {
        if !src_table.is_from_store(store) || !dst_table.is_from_store(store) {
            return Err(TableError::DifferentStores);
        }

        let dst_ty = dst_table.ty(store).ty();
        let src_ty = src_table.ty(store).ty();
        if dst_ty != src_ty {
            return Err(TableError::TypeMismatch {
                expected: dst_ty,
                found: src_ty,
            });
        }

        BackendTable::copy(store, &dst_table.0, dst_index, &src_table.0, src_index, len)
    }

    pub(crate) fn from_vm_extern(store: &mut impl AsStoreMut, ext: VMExternTable) -> Self {
        Self(BackendTable::from_vm_extern(store, ext))
    }

    /// Checks whether this `Table` can be used with the given context.
    pub fn is_from_store(&self, store: &impl AsStoreRef) -> bool {
        self.0.is_from_store(store)
    }

    pub(crate) fn to_vm_extern(&self) -> VMExtern {
        self.0.to_vm_extern()
    }

    /// Captures a memory-safe, store-independent symbolic snapshot of this `funcref` table
    /// across an ordered group of owning [`Instance`]s (for example `[&main_instance, &side_1, ...]`).
    ///
    /// Every non-null `funcref` slot in `0..self.size(store)`—whether pointing to a local
    /// WebAssembly function or an imported host/module function belonging to `instances`—is
    /// mapped to a portable [`SymbolicFuncRef`] `(instance_ordinal, FunctionIndex)` alongside
    /// the exact runtime table size (`self.size(store)`).
    ///
    /// # Errors
    ///
    /// Returns `Err` if `self` or any [`Instance`] in `instances` does not belong to `store`,
    /// if `self` is not a `funcref` table (for example an `externref` table), or if any slot
    /// holds an external `funcref` not owned or imported by `instances`.
    pub fn snapshot_function_table(
        &self,
        store: &impl AsStoreRef,
        instances: &[&Instance],
    ) -> Result<FunctionTableSnapshot, String> {
        match &self.0 {
            #[cfg(feature = "sys")]
            BackendTable::Sys(tbl) => {
                let (table_size, instance_function_counts, raw_entries) =
                    tbl.snapshot_function_table(store, instances)?;
                let entries = raw_entries
                    .into_vec()
                    .into_iter()
                    .map(|(slot_index, instance_ordinal, function_index)| FunctionTableEntry {
                        slot_index,
                        target: SymbolicFuncRef {
                            instance_ordinal,
                            function_index,
                        },
                    })
                    .collect::<Vec<_>>()
                    .into_boxed_slice();
                Ok(FunctionTableSnapshot {
                    table_size,
                    instance_function_counts,
                    entries,
                })
            }
            _ => Err(
                "snapshot_function_table is currently supported on the native sys backend"
                    .to_string(),
            ),
        }
    }

    /// Atomically validates and restores a [`FunctionTableSnapshot`] onto this `funcref` table,
    /// supporting both in-place rewind (including truncating slots added via `table.grow` after
    /// the snapshot and resetting cleared slots back to `FuncRef(None)`) and cross-[`crate::Store`]
    /// forking onto a fresh `&[&Instance]` group.
    ///
    /// Every symbolic `(instance_ordinal, FunctionIndex)` entry is re-bound against the target
    /// `instances` in `store`, ensuring zero dangling `VMFuncRef` pointers across `Instance`s or `Store`s.
    ///
    /// # Errors
    ///
    /// Returns `Err` (leaving this table unmodified) if `self` or any [`Instance`] in `instances`
    /// does not belong to `store`, if `self` is not a mutable `funcref` table, if `instances` does
    /// not match the snapshot's instance count and function counts, or if `snapshot.table_size()`
    /// violates this table's minimum/maximum bounds or the store's remaining table-element budget.
    pub fn restore_function_table(
        &self,
        store: &mut impl AsStoreMut,
        instances: &[&Instance],
        snapshot: &FunctionTableSnapshot,
    ) -> Result<(), String> {
        match &self.0 {
            #[cfg(feature = "sys")]
            BackendTable::Sys(tbl) => tbl.restore_function_table(
                store,
                instances,
                snapshot.table_size,
                &snapshot.instance_function_counts,
                snapshot
                    .entries
                    .iter()
                    .map(|e| (e.slot_index, e.target.instance_ordinal, e.target.function_index)),
            ),
            _ => Err(
                "restore_function_table is currently supported on the native sys backend"
                    .to_string(),
            ),
        }
    }
}

impl<'a> Exportable<'a> for Table {
    fn get_self_from_extern(ext: &'a Extern) -> Result<&'a Self, ExportError> {
        match ext {
            Extern::Table(table) => Ok(table),
            _ => Err(ExportError::IncompatibleType),
        }
    }
}

#[cfg(test)]
mod test {
    /// Check the example from <https://github.com/wasmerio/wasmer/issues/3197>.
    #[test]
    #[cfg_attr(
        feature = "v8",
        ignore = "growing tables in v8 is not currently supported"
    )]
    fn table_grow_issue_3197() {
        use crate::{Instance, Module, Store, Table, TableType, Type, Value, imports};

        const WAT: &str = r#"(module (table (import "env" "table") 100 funcref))"#;

        // Tests that the table type of `table` is compatible with the export in the WAT
        // This tests that `wasmer_types::types::is_table_compatible` works as expected.
        let mut store = Store::default();
        let module = Module::new(&store, WAT).unwrap();
        let ty = TableType::new(Type::FuncRef, 0, None);
        let table = Table::new(&mut store, ty, Value::FuncRef(None)).unwrap();
        table.grow(&mut store, 100, Value::FuncRef(None)).unwrap();
        assert_eq!(table.ty(&store).minimum(), 0);
        let imports = imports! {"env" => {"table" => table}};
        let _instance = Instance::new(&mut store, &module, &imports).unwrap();
    }
}
