use crate::{
    TableElement, VMExceptionObj, VMExternObj, VMFunction, VMFunctionEnvironment, VMGlobal,
    VMInstance, VMMemory, VMTable, VMTag,
};
use core::slice::Iter;
use std::{
    any::Any, cell::UnsafeCell, fmt, marker::PhantomData, num::NonZeroUsize, ptr::NonNull,
    sync::Arc,
};
use wasmer_types::{CompilerKind, RawValue, StoreId};

/// Trait to represent an object managed by a context. This is implemented on
/// the VM types managed by the context.
pub trait StoreObject: Sized {
    /// List the objects in the store.
    fn list(ctx: &StoreObjects) -> &Vec<Self>;

    /// List the objects in the store, mutably.
    fn list_mut(ctx: &mut StoreObjects) -> &mut Vec<Self>;
}

macro_rules! impl_context_object {
    ($($field:ident => $ty:ty,)*) => {
        $(
            impl StoreObject for $ty {
                fn list(ctx: &StoreObjects) -> &Vec<Self> {
                    &ctx.$field
                }
                fn list_mut(ctx: &mut StoreObjects) -> &mut Vec<Self> {
                    &mut ctx.$field
                }
            }
        )*
    };
}

impl_context_object! {
    functions => VMFunction,
    tables => VMTable,
    globals => VMGlobal,
    instances => VMInstance,
    memories => VMMemory,
    extern_objs => VMExternObj,
    exceptions => VMExceptionObj,
    tags => VMTag,
    function_environments => VMFunctionEnvironment,
}

/// How many table elements the tables of a store may hold together, and how
/// many they hold.
#[derive(Debug, Clone, Copy)]
struct TableElementBudget {
    max: u32,
    used: u32,
}

impl Default for TableElementBudget {
    fn default() -> Self {
        Self {
            max: u32::MAX,
            used: 0,
        }
    }
}

/// Set of objects managed by a context.
#[derive(Debug, Default)]
pub struct StoreObjects {
    id: StoreId,
    table_elements: TableElementBudget,
    memories: Vec<VMMemory>,
    tables: Vec<VMTable>,
    globals: Vec<VMGlobal>,
    functions: Vec<VMFunction>,
    instances: Vec<VMInstance>,
    #[cfg(all(unix, not(feature = "baremetal")))]
    interrupts: crate::interrupt_registry::StoreInterrupts,
    extern_objs: Vec<VMExternObj>,
    exceptions: Vec<VMExceptionObj>,
    tags: Vec<VMTag>,
    function_environments: Vec<VMFunctionEnvironment>,
    /// The compiler of the modules instantiated in the store.
    compiler: Option<CompilerKind>,
    /// What the objects above point into without owning it, such as the code
    /// of the modules instantiated in the store. Declared last, so that it is
    /// dropped after them.
    keep_alive: Vec<Arc<dyn Any + Send + Sync>>,
}

impl StoreObjects {
    /// Create a new instance of [`Self`]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: StoreId,
        memories: Vec<VMMemory>,
        tables: Vec<VMTable>,
        globals: Vec<VMGlobal>,
        functions: Vec<VMFunction>,
        instances: Vec<VMInstance>,
        extern_objs: Vec<VMExternObj>,
        exceptions: Vec<VMExceptionObj>,
        tags: Vec<VMTag>,
        function_environments: Vec<VMFunctionEnvironment>,
    ) -> Self {
        Self {
            id,
            table_elements: Default::default(),
            memories,
            tables,
            globals,
            functions,
            instances,
            #[cfg(all(unix, not(feature = "baremetal")))]
            interrupts: Default::default(),
            extern_objs,
            function_environments,
            exceptions,
            tags,
            compiler: None,
            keep_alive: Vec::new(),
        }
    }

    /// Keeps `owner` alive as long as the store.
    ///
    /// The store's instances, tables and functions hold raw pointers into
    /// what `owner` owns, such as the native code of a module. Keeping the
    /// same owner again does nothing.
    pub fn keep_alive(&mut self, owner: Arc<dyn Any + Send + Sync>) {
        if !self
            .keep_alive
            .iter()
            .any(|kept| std::ptr::addr_eq(Arc::as_ptr(kept), Arc::as_ptr(&owner)))
        {
            self.keep_alive.push(owner);
        }
    }

    /// Records that the store runs code built by `compiler`.
    ///
    /// The first module instantiated in the store decides its compiler.
    /// Returns the compiler of the store if it is another one.
    pub fn use_compiler(&mut self, compiler: CompilerKind) -> Result<(), CompilerKind> {
        match *self.compiler.get_or_insert(compiler) {
            current if current == compiler => Ok(()),
            current => Err(current),
        }
    }

    /// The compiler of the modules instantiated in the store, if any.
    pub fn compiler(&self) -> Option<CompilerKind> {
        self.compiler
    }

    /// Returns the stable address read by compiled interrupt polls, allocating
    /// the poll page if needed, or null if the instance has no polls.
    pub fn interrupt_page_addr(&self, has_polls: bool) -> Result<*const u8, &str> {
        if !has_polls {
            return Ok(std::ptr::null());
        }
        #[cfg(all(unix, not(feature = "baremetal")))]
        {
            self.interrupts.page().as_ptr()
        }
        #[cfg(not(all(unix, not(feature = "baremetal"))))]
        {
            // Artifacts with polls can also run where interrupts are disabled.
            static READABLE_BYTE: u8 = 0;
            Ok(&raw const READABLE_BYTE)
        }
    }

    /// The interrupt state of this store.
    #[cfg(all(unix, not(feature = "baremetal")))]
    pub(crate) fn interrupts(&self) -> &crate::interrupt_registry::StoreInterrupts {
        &self.interrupts
    }

    /// A handle that can interrupt this store from any thread.
    #[cfg(all(unix, not(feature = "baremetal")))]
    pub fn interrupt_handle(&self) -> crate::interrupt_registry::InterruptHandle {
        self.interrupts.handle()
    }

    /// Returns the ID of this context.
    pub fn id(&self) -> StoreId {
        self.id
    }

    /// Sets the ID of this store
    pub fn set_id(&mut self, id: StoreId) {
        self.id = id;
    }

    /// Sets how many table elements all the tables of the store may hold
    /// together. Without a limit set, they may hold any number.
    pub fn set_max_table_elements(&mut self, max: u32) {
        self.table_elements.max = max;
    }

    /// Returns how many more table elements the tables of the store may hold.
    pub(crate) fn table_elements_room(&self) -> u32 {
        self.table_elements
            .max
            .saturating_sub(self.table_elements.used)
    }

    /// Charges `count` table elements to the store, for a table that is
    /// created or grown. Returns an error, charging nothing, if the store has
    /// no room for them.
    pub fn reserve_table_elements(&mut self, count: u32) -> Result<(), String> {
        let room = self.table_elements_room();
        if count > room {
            return Err(format!(
                "Table elements ({count}) exceed the room left in the store ({room})"
            ));
        }
        self.table_elements.used += count;
        Ok(())
    }

    /// Grows `table` by `delta` elements, within the room the store has for
    /// table elements.
    ///
    /// Returns the previous size of the table, or `None` if the table or the
    /// store has no room for `delta` more elements.
    pub fn grow_table(
        &mut self,
        table: InternalStoreHandle<VMTable>,
        delta: u32,
        init_value: TableElement,
    ) -> Option<u32> {
        self.reserve_table_elements(delta).ok()?;
        let result = table.get_mut(self).grow(delta, init_value);
        if result.is_none() {
            // The table could not grow: give back what was reserved for it.
            self.table_elements.used -= delta;
        }
        result
    }

    /// Returns a pair of mutable references from two handles.
    ///
    /// Panics if both handles point to the same object.
    pub fn get_2_mut<T: StoreObject>(
        &mut self,
        a: InternalStoreHandle<T>,
        b: InternalStoreHandle<T>,
    ) -> (&mut T, &mut T) {
        assert_ne!(a.index(), b.index());
        // Handles are 1-based, like `InternalStoreHandle::get`.
        let [a, b] = T::list_mut(self)
            .get_disjoint_mut([a.index() - 1, b.index() - 1])
            .expect("store handle out of range");
        (a, b)
    }

    /// Return an immutable iterator over all globals
    pub fn iter_globals(&self) -> Iter<'_, VMGlobal> {
        self.globals.iter()
    }

    /// Return an vector of all globals and converted to u128
    pub fn as_u128_globals(&self) -> Vec<u128> {
        self.iter_globals()
            .map(|v| unsafe { v.vmglobal().as_ref().val.u128() })
            .collect()
    }

    /// Set a global, at index idx. Will panic if idx is out of range
    /// Safety: the caller should check that the raw value is compatible
    /// with destination VMGlobal type
    pub fn set_global_unchecked(&self, idx: usize, val: u128) {
        assert!(idx < self.globals.len());
        unsafe {
            self.globals[idx].vmglobal().as_mut().val = RawValue::from(val);
        }
    }

    /// Captures a memory-safe symbolic snapshot of a `funcref` table across an ordered
    /// slice of owning `VMInstance` handles inside this store (`CHK-03`).
    ///
    /// Returns `(table_size, instance_function_counts, entries)` where:
    /// - `table_size` is the runtime length (`table.size()`) at snapshot time,
    /// - `instance_function_counts` holds `(num_imported_functions, total_functions)` for each
    ///   instance in `instances`, and
    /// - `entries` holds sorted `(slot_index, instance_ordinal, FunctionIndex)` triples for
    ///   every non-null `FuncRef` slot in `0..table_size`.
    ///
    /// Returns `Err` if `table` is not a `funcref` table or if any non-null slot holds an
    /// external `VMFuncRef` not defined or imported by any instance in `instances`.
    #[allow(clippy::type_complexity)]
    pub fn snapshot_function_table(
        &self,
        table: InternalStoreHandle<VMTable>,
        instances: &[InternalStoreHandle<VMInstance>],
    ) -> Result<
        (
            u32,
            Box<[(u32, u32)]>,
            Box<[(u32, u32, wasmer_types::FunctionIndex)]>,
        ),
        String,
    > {
        struct LocalFuncrefRange {
            base: usize,
            end: usize,
            ordinal: u32,
            num_imported: u32,
        }

        let vm_table = self
            .tables
            .get(table.index() - 1)
            .ok_or_else(|| "table handle out of range in StoreObjects".to_string())?;
        let raw_slots = vm_table.raw_funcref_slice()?;
        let table_size = vm_table.size();

        let mut instance_counts = Vec::with_capacity(instances.len());
        let mut local_ranges = Vec::with_capacity(instances.len());
        for (ord_usize, &inst_handle) in instances.iter().enumerate() {
            let ordinal = u32::try_from(ord_usize)
                .map_err(|_| "instance group length exceeds u32".to_string())?;
            let vm_inst = self
                .instances
                .get(inst_handle.index() - 1)
                .ok_or_else(|| {
                    format!("instance handle at ordinal {ordinal} out of range in StoreObjects")
                })?;
            let (num_imported, total_funcs) = vm_inst.function_counts()?;
            instance_counts.push((num_imported, total_funcs));
            let local_slice = vm_inst.local_funcrefs_slice();
            if !local_slice.is_empty() {
                let base = local_slice.as_ptr() as usize;
                let end = base + std::mem::size_of_val(local_slice);
                local_ranges.push(LocalFuncrefRange {
                    base,
                    end,
                    ordinal,
                    num_imported,
                });
            }
        }

        local_ranges.sort_unstable_by_key(|r| (r.base, r.ordinal));
        local_ranges.dedup_by_key(|r| r.base);

        let elem_size = std::mem::size_of::<crate::VMCallerCheckedAnyfunc>();
        let mut imported_lookup: Option<
            std::collections::HashMap<usize, (u32, wasmer_types::FunctionIndex)>,
        > = None;
        let mut entries = Vec::new();

        for (slot_usize, raw_elem) in raw_slots.iter().enumerate() {
            // SAFETY: `vm_table.raw_funcref_slice()` verified `vm_table.ty().ty() == Type::FuncRef`,
            // so every `RawTableElement` union in `raw_slots` holds a valid `Option<VMFuncRef>`.
            let Some(vm_funcref) = (unsafe { raw_elem.func_ref }) else {
                continue;
            };
            let slot_idx = u32::try_from(slot_usize)
                .map_err(|_| "table slot index exceeds u32".to_string())?;
            let ptr = vm_funcref.0.as_ptr() as usize;

            let matched_local = if local_ranges.len() <= 4 {
                local_ranges.iter().find(|r| ptr >= r.base && ptr < r.end)
            } else {
                let pos = local_ranges.partition_point(|r| r.base <= ptr);
                pos.checked_sub(1).and_then(|i| {
                    let r = &local_ranges[i];
                    (ptr < r.end).then_some(r)
                })
            };

            if let Some(r) = matched_local {
                let byte_off = ptr - r.base;
                if byte_off % elem_size == 0 {
                    let local_offset = u32::try_from(byte_off / elem_size)
                        .map_err(|_| "local function index exceeds u32".to_string())?;
                    let func_idx =
                        wasmer_types::FunctionIndex::from_u32(r.num_imported + local_offset);
                    entries.push((slot_idx, r.ordinal, func_idx));
                    continue;
                }
            }

            let map = imported_lookup.get_or_insert_with(|| {
                let mut m = std::collections::HashMap::new();
                for (ord_usize, &inst_handle) in instances.iter().enumerate() {
                    let ordinal = u32::try_from(ord_usize).unwrap_or(u32::MAX);
                    let vm_inst = &self.instances[inst_handle.index() - 1];
                    for (imp_idx, imp_ptr) in vm_inst.imported_funcrefs_slice().iter().enumerate() {
                        if let Ok(imp_u32) = u32::try_from(imp_idx) {
                            m.entry(imp_ptr.as_ptr() as usize).or_insert((
                                ordinal,
                                wasmer_types::FunctionIndex::from_u32(imp_u32),
                            ));
                        }
                    }
                }
                m
            });

            if let Some(&(ord, func_idx)) = map.get(&ptr) {
                entries.push((slot_idx, ord, func_idx));
            } else {
                return Err(format!(
                    "table slot {slot_idx} holds an external FuncRef not owned or imported by any provided Instance"
                ));
            }
        }

        Ok((
            table_size,
            instance_counts.into_boxed_slice(),
            entries.into_boxed_slice(),
        ))
    }

    /// Atomically validates and restores a symbolic `funcref` table snapshot onto `table`,
    /// resolving every `(instance_ordinal, FunctionIndex)` against `instances` inside this store
    /// and resizing or truncating `table` to `target_table_size` (`CHK-03`).
    pub fn restore_function_table<I>(
        &mut self,
        table: InternalStoreHandle<VMTable>,
        instances: &[InternalStoreHandle<VMInstance>],
        target_table_size: u32,
        expected_instance_counts: &[(u32, u32)],
        entries: I,
    ) -> Result<(), String>
    where
        I: IntoIterator<Item = (u32, u32, wasmer_types::FunctionIndex)> + Clone,
    {
        let table_vec_idx = table.index() - 1;
        let Some(vm_table) = self.tables.get(table_vec_idx) else {
            return Err("table handle out of range in StoreObjects".to_string());
        };
        if vm_table.ty().ty() != wasmer_types::Type::FuncRef {
            return Err(format!(
                "function table restore requires a funcref table, found {}",
                vm_table.ty().ty()
            ));
        }
        if vm_table.style().is_readonly() {
            return Err("cannot restore into a readonly fixed funcref table".to_string());
        }
        let min_size = vm_table.ty().minimum();
        if target_table_size < min_size {
            return Err(format!(
                "snapshot table size ({target_table_size}) is smaller than target table minimum ({min_size})"
            ));
        }
        if let Some(max_size) = vm_table.ty().maximum()
            && target_table_size > max_size
        {
            return Err(format!(
                "snapshot table size ({target_table_size}) exceeds target table maximum ({max_size})"
            ));
        }
        let old_size = vm_table.size();
        if target_table_size > old_size {
            let grow_delta = target_table_size - old_size;
            let room = self.table_elements_room();
            if grow_delta > room {
                return Err(format!(
                    "Table elements ({grow_delta}) exceed the room left in the store ({room})"
                ));
            }
        }

        if instances.len() != expected_instance_counts.len() {
            return Err(format!(
                "instance group length mismatch: provided {}, snapshot expected {}",
                instances.len(),
                expected_instance_counts.len()
            ));
        }
        for (ord_usize, (&inst_handle, &(exp_imported, exp_total))) in instances
            .iter()
            .zip(expected_instance_counts.iter())
            .enumerate()
        {
            let Some(vm_inst) = self.instances.get(inst_handle.index() - 1) else {
                return Err(format!(
                    "instance handle at ordinal {ord_usize} out of range in StoreObjects"
                ));
            };
            let (act_imported, act_total) = vm_inst.function_counts()?;
            if act_imported != exp_imported || act_total != exp_total {
                return Err(format!(
                    "instance ordinal {ord_usize} function count mismatch: instance has ({act_imported} imported, {act_total} total), snapshot expected ({exp_imported} imported, {exp_total} total)"
                ));
            }
        }

        // Pass 1: validate every slot and symbolic target before mutating any state.
        let mut prev_slot: Option<u32> = None;
        for (slot_idx, inst_ord, func_idx) in entries.clone() {
            if slot_idx >= target_table_size {
                return Err(format!(
                    "snapshot table slot {slot_idx} out of bounds for table size {target_table_size}"
                ));
            }
            if let Some(prev) = prev_slot
                && slot_idx <= prev
            {
                return Err(format!(
                    "snapshot table slots must be strictly ascending: {slot_idx} after {prev}"
                ));
            }
            prev_slot = Some(slot_idx);
            let Ok(ord_usize) = usize::try_from(inst_ord) else {
                return Err("instance ordinal exceeds usize".to_string());
            };
            let Some(&(_, exp_total)) = expected_instance_counts.get(ord_usize) else {
                return Err(format!(
                    "snapshot entry at slot {slot_idx} references out-of-bounds instance ordinal {inst_ord}"
                ));
            };
            if func_idx.as_u32() >= exp_total {
                return Err(format!(
                    "snapshot entry at slot {slot_idx} references out-of-bounds function index {} on instance ordinal {inst_ord} (total {exp_total})",
                    func_idx.as_u32()
                ));
            }
        }

        // Pass 2: split-borrow `self.instances`, `self.tables`, and `self.table_elements`
        // to resize/truncate, clear, and write resolved target `VMFuncRef`s with zero temporary allocations.
        let instances_storage = &self.instances;
        let vm_table_mut = &mut self.tables[table_vec_idx];
        let (raw_slots, fixed_cache) = vm_table_mut.reset_funcrefs_for_restore(target_table_size)?;
        if target_table_size > old_size {
            self.table_elements.used += target_table_size - old_size;
        } else if target_table_size < old_size {
            self.table_elements.used = self
                .table_elements
                .used
                .saturating_sub(old_size - target_table_size);
        }

        for (slot_idx, inst_ord, func_idx) in entries {
            let inst_handle = instances[inst_ord as usize];
            let vm_inst = &instances_storage[inst_handle.index() - 1];
            let Some(funcref) = vm_inst.checked_func_ref(func_idx) else {
                return Err(format!(
                    "failed to resolve function {} on instance ordinal {inst_ord}",
                    func_idx.as_u32()
                ));
            };
            let slot_usize = slot_idx as usize;
            raw_slots[slot_usize] = crate::table::RawTableElement {
                func_ref: Some(funcref),
            };
            if let Some(base) = fixed_cache {
                // SAFETY: `slot_usize < target_table_size` was validated in Pass 1 and
                // `base` points to `target_table_size` inline `VMCallerCheckedAnyfunc` records.
                unsafe {
                    *base.as_ptr().add(slot_usize) =
                        crate::table::anyfunc_from_funcref(Some(funcref));
                }
            }
        }

        Ok(())
    }

    /// Atomically snapshots an ordered dynamic-linking group of unique `VMInstance`s
    /// (`[main, side_1, ..., side_k]`) together with zero or more shared `funcref` `VMTable`s (`CHK-04`).
    ///
    /// Returns `(instance_function_counts, instance_mutable_globals, table_snapshots)`.
    #[allow(clippy::type_complexity)]
    pub fn snapshot_instance_group(
        &self,
        instances: &[InternalStoreHandle<VMInstance>],
        tables: &[InternalStoreHandle<VMTable>],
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
        if instances.is_empty() {
            return Err("instance group must contain at least one Instance".to_string());
        }
        for i in 0..instances.len() {
            for j in (i + 1)..instances.len() {
                if instances[i] == instances[j] {
                    return Err(format!(
                        "duplicate Instance handle in group at ordinals {i} and {j}"
                    ));
                }
            }
        }
        for i in 0..tables.len() {
            for j in (i + 1)..tables.len() {
                if tables[i] == tables[j] {
                    return Err(format!(
                        "duplicate Table handle in group at ordinals {i} and {j}"
                    ));
                }
            }
        }

        let mut func_counts = Vec::with_capacity(instances.len());
        let mut globals_snaps = Vec::with_capacity(instances.len());
        for (ord, &inst_handle) in instances.iter().enumerate() {
            let vm_inst = self
                .instances
                .get(inst_handle.index() - 1)
                .ok_or_else(|| {
                    format!("instance handle at ordinal {ord} out of range in StoreObjects")
                })?;
            func_counts.push(vm_inst.function_counts()?);
            let g_snap = vm_inst
                .snapshot_mutable_globals()
                .map_err(|e| format!("instance ordinal {ord}: {e}"))?;
            globals_snaps.push(g_snap);
        }

        let mut table_snaps = Vec::with_capacity(tables.len());
        for (t_ord, &tbl_handle) in tables.iter().enumerate() {
            let t_snap = self
                .snapshot_function_table(tbl_handle, instances)
                .map_err(|e| format!("table ordinal {t_ord}: {e}"))?;
            table_snaps.push(t_snap);
        }

        Ok((
            func_counts.into_boxed_slice(),
            globals_snaps.into_boxed_slice(),
            table_snaps.into_boxed_slice(),
        ))
    }

    /// Atomically validates across ALL instances and tables in Pass 1 and restores all
    /// mutable globals and symbolic `funcref` tables in Pass 2 (`CHK-04`).
    ///
    /// Guarantees zero partial state mutation if any instance or table fails validation.
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    pub fn restore_instance_group<'a, TblIter, EntryIter>(
        &mut self,
        instances: &[InternalStoreHandle<VMInstance>],
        tables: &[InternalStoreHandle<VMTable>],
        expected_instance_counts: &[(u32, u32)],
        instance_globals: &[(u32, &'a [(u32, wasmer_types::Type, u128)])],
        table_snapshots: TblIter,
    ) -> Result<(), String>
    where
        TblIter: IntoIterator<Item = (u32, &'a [(u32, u32)], EntryIter)> + Clone,
        EntryIter: IntoIterator<Item = (u32, u32, wasmer_types::FunctionIndex)> + Clone,
    {
        if instances.is_empty() {
            return Err("instance group must contain at least one Instance".to_string());
        }
        if instances.len() != expected_instance_counts.len()
            || instances.len() != instance_globals.len()
        {
            return Err(format!(
                "instance group length mismatch: provided {}, snapshot expected {}",
                instances.len(),
                expected_instance_counts.len()
            ));
        }
        for i in 0..instances.len() {
            for j in (i + 1)..instances.len() {
                if instances[i] == instances[j] {
                    return Err(format!(
                        "duplicate Instance handle in group at ordinals {i} and {j}"
                    ));
                }
            }
        }
        for i in 0..tables.len() {
            for j in (i + 1)..tables.len() {
                if tables[i] == tables[j] {
                    return Err(format!(
                        "duplicate Table handle in group at ordinals {i} and {j}"
                    ));
                }
            }
        }

        // Global Pass 1A: validate every Instance's function counts and mutable globals schema.
        for (ord, &inst_handle) in instances.iter().enumerate() {
            let Some(vm_inst) = self.instances.get(inst_handle.index() - 1) else {
                return Err(format!(
                    "instance handle at ordinal {ord} out of range in StoreObjects"
                ));
            };
            let (act_imported, act_total) = vm_inst.function_counts()?;
            let (exp_imported, exp_total) = expected_instance_counts[ord];
            if act_imported != exp_imported || act_total != exp_total {
                return Err(format!(
                    "instance ordinal {ord} function count mismatch: instance has ({act_imported} imported, {act_total} total), snapshot expected ({exp_imported} imported, {exp_total} total)"
                ));
            }
            let (exp_total_globals, glob_entries) = instance_globals[ord];
            vm_inst
                .validate_mutable_globals_restore(exp_total_globals, glob_entries)
                .map_err(|e| format!("instance ordinal {ord}: {e}"))?;
        }

        // Global Pass 1B: validate every Table's type, bounds, entries, and aggregate Store budget.
        let mut snap_table_count = 0usize;
        let mut net_used = i64::from(self.table_elements.used);
        let mut tbl_iter_check = table_snapshots.clone().into_iter();
        for (t_ord, &tbl_handle) in tables.iter().enumerate() {
            let Some((target_table_size, tbl_inst_counts, entries)) = tbl_iter_check.next() else {
                return Err(format!(
                    "table count mismatch: provided {}, snapshot expected {snap_table_count}",
                    tables.len()
                ));
            };
            snap_table_count += 1;

            if tbl_inst_counts != expected_instance_counts {
                return Err(format!(
                    "table ordinal {t_ord} instance function counts do not match group snapshot"
                ));
            }
            let Some(vm_table) = self.tables.get(tbl_handle.index() - 1) else {
                return Err(format!(
                    "table handle at ordinal {t_ord} out of range in StoreObjects"
                ));
            };
            if vm_table.ty().ty() != wasmer_types::Type::FuncRef {
                return Err(format!(
                    "table ordinal {t_ord}: restore requires a funcref table, found {}",
                    vm_table.ty().ty()
                ));
            }
            if vm_table.style().is_readonly() {
                return Err(format!(
                    "table ordinal {t_ord}: cannot restore into a readonly fixed funcref table"
                ));
            }
            let min_size = vm_table.ty().minimum();
            if target_table_size < min_size {
                return Err(format!(
                    "table ordinal {t_ord}: snapshot table size ({target_table_size}) is smaller than target table minimum ({min_size})"
                ));
            }
            if let Some(max_size) = vm_table.ty().maximum()
                && target_table_size > max_size
            {
                return Err(format!(
                    "table ordinal {t_ord}: snapshot table size ({target_table_size}) exceeds target table maximum ({max_size})"
                ));
            }

            let mut prev_slot: Option<u32> = None;
            for (slot_idx, inst_ord, func_idx) in entries {
                if slot_idx >= target_table_size {
                    return Err(format!(
                        "table ordinal {t_ord}: snapshot slot {slot_idx} out of bounds for table size {target_table_size}"
                    ));
                }
                if let Some(prev) = prev_slot
                    && slot_idx <= prev
                {
                    return Err(format!(
                        "table ordinal {t_ord}: snapshot slots must be strictly ascending: {slot_idx} after {prev}"
                    ));
                }
                prev_slot = Some(slot_idx);
                let Ok(ord_usize) = usize::try_from(inst_ord) else {
                    return Err(format!(
                        "table ordinal {t_ord}: instance ordinal exceeds usize"
                    ));
                };
                let Some(&(_, exp_total)) = expected_instance_counts.get(ord_usize) else {
                    return Err(format!(
                        "table ordinal {t_ord}: slot {slot_idx} references out-of-bounds instance ordinal {inst_ord}"
                    ));
                };
                if func_idx.as_u32() >= exp_total {
                    return Err(format!(
                        "table ordinal {t_ord}: slot {slot_idx} references out-of-bounds function index {} on instance ordinal {inst_ord} (total {exp_total})",
                        func_idx.as_u32()
                    ));
                }
            }

            net_used += i64::from(target_table_size) - i64::from(vm_table.size());
        }
        let extra = tbl_iter_check.count();
        if extra > 0 {
            return Err(format!(
                "table count mismatch: provided {}, snapshot expected {}",
                tables.len(),
                snap_table_count + extra
            ));
        }

        if net_used > i64::from(self.table_elements.max) {
            let needed = net_used - i64::from(self.table_elements.used);
            let room = self.table_elements_room();
            return Err(format!(
                "Table elements ({needed}) exceed the room left in the store ({room})"
            ));
        }

        // Global Pass 2: all instances and all tables passed validation; commit atomically!
        for (ord, &inst_handle) in instances.iter().enumerate() {
            self.instances[inst_handle.index() - 1]
                .apply_mutable_globals_restore_unchecked(instance_globals[ord].1);
        }

        let instances_storage = &self.instances;
        let tables_storage = &mut self.tables;
        for (&tbl_handle, (target_table_size, _, entries)) in tables.iter().zip(table_snapshots) {
            let vm_table_mut = &mut tables_storage[tbl_handle.index() - 1];
            let (raw_slots, fixed_cache) =
                vm_table_mut.reset_funcrefs_for_restore(target_table_size)?;
            for (slot_idx, inst_ord, func_idx) in entries {
                let inst_handle = instances[inst_ord as usize];
                let vm_inst = &instances_storage[inst_handle.index() - 1];
                let Some(funcref) = vm_inst.checked_func_ref(func_idx) else {
                    return Err(format!(
                        "failed to resolve function {} on instance ordinal {inst_ord}",
                        func_idx.as_u32()
                    ));
                };
                let slot_usize = slot_idx as usize;
                raw_slots[slot_usize] = crate::table::RawTableElement {
                    func_ref: Some(funcref),
                };
                if let Some(base) = fixed_cache {
                    // SAFETY: `slot_usize < target_table_size` was validated in Pass 1B and
                    // `base` points to `target_table_size` inline `VMCallerCheckedAnyfunc` records.
                    unsafe {
                        *base.as_ptr().add(slot_usize) =
                            crate::table::anyfunc_from_funcref(Some(funcref));
                    }
                }
            }
        }
        self.table_elements.used = if net_used <= 0 {
            0
        } else {
            u32::try_from(net_used).unwrap_or(self.table_elements.max)
        };

        Ok(())
    }
}

/// Handle to an object managed by a context.
///
/// Internally this is just an integer index into a context. A reference to the
/// context must be passed in separately to access the actual object.
#[cfg_attr(feature = "artifact-size", derive(loupe::MemoryUsage))]
pub struct StoreHandle<T> {
    id: StoreId,
    internal: InternalStoreHandle<T>,
}

impl<T> Clone for StoreHandle<T> {
    fn clone(&self) -> Self {
        Self {
            id: self.id,
            internal: self.internal,
        }
    }
}

impl<T> std::hash::Hash for StoreHandle<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.id.hash(state);
        self.internal.idx.hash(state);
    }
}

impl<T: StoreObject> fmt::Debug for StoreHandle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoreHandle")
            .field("id", &self.id)
            .field("internal", &self.internal.index())
            .finish()
    }
}

impl<T: StoreObject> PartialEq for StoreHandle<T> {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.internal == other.internal
    }
}

impl<T: StoreObject> Eq for StoreHandle<T> {}

/// The panic of a [`StoreHandle`] used with another store's objects. Out of
/// line, and given the ids by value: an `assert_eq!` in place would take their
/// addresses, which keeps whatever holds the handle in memory on every lookup.
#[cold]
#[inline(never)]
#[track_caller]
fn wrong_context(handle: StoreId, ctx: StoreId) -> ! {
    panic!(
        "object used with the wrong context: the handle is of {handle:?}, the objects are {ctx:?}"
    )
}

impl<T: StoreObject> StoreHandle<T> {
    /// Moves the given object into a context and returns a handle to it.
    pub fn new(ctx: &mut StoreObjects, val: T) -> Self {
        Self {
            id: ctx.id,
            internal: InternalStoreHandle::new(ctx, val),
        }
    }

    /// Returns a reference to the object that this handle points to.
    #[inline]
    pub fn get<'a>(&self, ctx: &'a StoreObjects) -> &'a T {
        if self.id != ctx.id {
            wrong_context(self.id, ctx.id);
        }
        self.internal.get(ctx)
    }

    /// Returns a mutable reference to the object that this handle points to.
    #[inline]
    pub fn get_mut<'a>(&self, ctx: &'a mut StoreObjects) -> &'a mut T {
        if self.id != ctx.id {
            wrong_context(self.id, ctx.id);
        }
        self.internal.get_mut(ctx)
    }

    /// Returns the internal handle contains within this handle.
    pub fn internal_handle(&self) -> InternalStoreHandle<T> {
        self.internal
    }

    /// Returns the ID of the context associated with the handle.
    pub fn store_id(&self) -> StoreId {
        self.id
    }

    /// Overrides the store id with a new ID
    pub fn set_store_id(&mut self, id: StoreId) {
        self.id = id;
    }

    /// Constructs a `StoreHandle` from a `StoreId` and an `InternalStoreHandle`.
    ///
    /// # Safety
    /// Handling `InternalStoreHandle` values is unsafe because they do not track context ID.
    pub unsafe fn from_internal(id: StoreId, internal: InternalStoreHandle<T>) -> Self {
        Self { id, internal }
    }
}

/// Internal handle to an object owned by the current context.
///
/// Unlike `StoreHandle` this does not track the context ID: it is only
/// intended to be used within objects already owned by a context.
#[repr(transparent)]
pub struct InternalStoreHandle<T> {
    // Use a NonZero here to reduce the size of Option<InternalStoreHandle>.
    idx: NonZeroUsize,
    marker: PhantomData<fn() -> T>,
}

#[cfg(feature = "artifact-size")]
impl<T> loupe::MemoryUsage for InternalStoreHandle<T> {
    fn size_of_val(&self, _tracker: &mut dyn loupe::MemoryUsageTracker) -> usize {
        std::mem::size_of_val(self)
    }
}

impl<T> Clone for InternalStoreHandle<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for InternalStoreHandle<T> {}

impl<T> fmt::Debug for InternalStoreHandle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InternalStoreHandle")
            .field("idx", &self.idx)
            .finish()
    }
}
impl<T> PartialEq for InternalStoreHandle<T> {
    fn eq(&self, other: &Self) -> bool {
        self.idx == other.idx
    }
}
impl<T> Eq for InternalStoreHandle<T> {}

impl<T: StoreObject> InternalStoreHandle<T> {
    /// Moves the given object into a context and returns a handle to it.
    pub fn new(ctx: &mut StoreObjects, val: T) -> Self {
        let list = T::list_mut(ctx);
        let idx = NonZeroUsize::new(list.len() + 1).unwrap();
        list.push(val);
        Self {
            idx,
            marker: PhantomData,
        }
    }

    /// Returns a reference to the object that this handle points to.
    pub fn get<'a>(&self, ctx: &'a StoreObjects) -> &'a T {
        &T::list(ctx)[self.idx.get() - 1]
    }

    /// Returns a mutable reference to the object that this handle points to.
    pub fn get_mut<'a>(&self, ctx: &'a mut StoreObjects) -> &'a mut T {
        &mut T::list_mut(ctx)[self.idx.get() - 1]
    }

    pub(crate) fn index(&self) -> usize {
        self.idx.get()
    }

    pub(crate) fn from_index(idx: usize) -> Option<Self> {
        NonZeroUsize::new(idx).map(|idx| Self {
            idx,
            marker: PhantomData,
        })
    }
}

/// Data used by the generated code is generally located inline within the
/// `VMContext` for items defined in an instance. Host-defined objects are
/// allocated separately and owned directly by the context.
pub enum MaybeInstanceOwned<T> {
    /// The data is owned here.
    Host(Box<UnsafeCell<T>>),

    /// The data is stored inline in the `VMContext` of an instance.
    Instance(NonNull<T>),
}

impl<T> MaybeInstanceOwned<T> {
    /// Returns underlying pointer to the VM data.
    pub fn as_ptr(&self) -> NonNull<T> {
        match self {
            Self::Host(p) => unsafe { NonNull::new_unchecked(p.get()) },
            Self::Instance(p) => *p,
        }
    }
}

impl<T> std::fmt::Debug for MaybeInstanceOwned<T>
where
    T: std::fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Host(p) => {
                write!(f, "host(")?;
                p.as_ref().fmt(f)?;
                write!(f, ")")
            }
            Self::Instance(p) => {
                write!(f, "instance(")?;
                unsafe { p.as_ref().fmt(f)? };
                write!(f, ")")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[should_panic(expected = "object used with the wrong context")]
    fn a_handle_used_with_other_objects_panics() {
        let mut ours = StoreObjects::default();
        let theirs = StoreObjects::default();
        let handle = StoreHandle::new(&mut ours, VMFunctionEnvironment::new(1u8));
        handle.get(&theirs);
    }
}
