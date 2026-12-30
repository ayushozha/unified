//! One store's instance of a side module, staged until every store has its own.
use std::{
    collections::{BTreeMap, btree_map::Entry},
    ops::Range,
};
use wasmer::{
    AsStoreMut, FrozenExports, Function, Imports, Instance, Memory, Module, RuntimeError, Table,
    Value,
};

fn error(error: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::new(error.to_string())
}

/// Store-affine exported handles and compiled code, without the JS-only !Send
/// Rust Instance wrapper. The native Store owns VMInstance allocations; exported
/// JS functions retain their engine module-instance closure. Match the lifetime
/// proven by api/tests/instance.rs::exports_work_after_multiple_instances_have_been_freed.
#[derive(Clone)]
pub(crate) struct BoundModule {
    pub(crate) exports: FrozenExports,
    /// The instance's code, kept with the handles into it.
    _module: Module,
    attachments: Option<wasix_exec::InstanceAttachments>,
}
impl BoundModule {
    pub(crate) fn new(instance: &Instance) -> Self {
        Self {
            exports: instance.exports.clone(),
            _module: instance.module().clone(),
            attachments: None,
        }
    }

    /// Calls the exported function `name`, one of the linker's helpers, if the module has it.
    /// A helper calls no import, so it runs to its end inside this slice of the store.
    pub(crate) fn call_helper(
        &self,
        store: &mut impl AsStoreMut,
        name: &str,
        args: &[Value],
    ) -> Result<(), RuntimeError> {
        match self.exports.get_function(name) {
            Ok(function) => function.call(store, args).map(drop),
            Err(_) => Ok(()),
        }
    }
}

struct StagedSlot {
    /// The module-local function that claimed this slot.
    index: u32,
    /// Element segments have already written their slots unless an alias needs rebinding.
    write: Option<Function>,
}

/// A side module instantiated as it was built. The engine ran its start function and placed
/// its element segments, both inside ranges no guest code can reach before publication:
/// `fresh_memory` and the module's part of the table. Rollback empties them again; the
/// coordinator rolls back on the owning store, or publishes once every store is staged.
pub(crate) struct StagedExports {
    instance: BoundModule,
    memory: Memory,
    table: Table,
    fresh_memory: Vec<Range<u64>>,
    slots: BTreeMap<u32, StagedSlot>,
    /// Slots that hold a function now: the element segments', then the applied ones.
    filled: Vec<u32>,
    applied: bool,
}

impl StagedExports {
    /// Instantiates `module` with `imports`, which must name this store's `memory` and `table`.
    /// `placed` is where the module's element segments put which function, as its metadata
    /// says. A failure leaves `fresh_memory` zeroed and the element slots empty.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn instantiate(
        store: &mut impl AsStoreMut,
        module: &Module,
        imports: &mut Imports,
        memory: Memory,
        table: Table,
        fresh_memory: &[Range<u64>],
        fresh_table: &[Range<u64>],
        placed: &BTreeMap<u32, u32>,
        hooks: Option<&wasix_exec::InstanceHooks>,
    ) -> Result<Self, RuntimeError> {
        check_imports(module, imports, &memory, &table)?;
        for range in fresh_memory {
            if range.end > memory.view(&*store).data_size() {
                return Err(error("side module exceeds memory capacity"));
            }
        }
        if let Some(slot) = placed
            .keys()
            .find(|slot| **slot < 3 || !fresh_table.iter().any(|r| r.contains(&u64::from(**slot))))
        {
            return Err(error(format!(
                "element slot {slot} is outside fresh reservation"
            )));
        }
        let end = fresh_table.iter().map(|range| range.end).max().unwrap_or(0);
        let end = u32::try_from(end).map_err(error)?;
        let size = table.size(&*store);
        if end > size {
            table.grow(store, end - size, Value::FuncRef(None))?;
        }
        if let Some(slot) = placed
            .keys()
            .find(|slot| !matches!(table.get(store, **slot), Some(Value::FuncRef(None))))
        {
            return Err(error(format!("element slot {slot} is occupied")));
        }
        let attachments = hooks
            .map(|hooks| hooks.prepare(module, &mut store.as_store_mut(), imports))
            .transpose()?;
        let mut staged = Self {
            instance: BoundModule {
                exports: wasmer::Exports::new().into(),
                _module: module.clone(),
                attachments: None,
            },
            memory,
            table,
            fresh_memory: fresh_memory.to_vec(),
            slots: placed
                .iter()
                .map(|(&slot, &index)| (slot, StagedSlot { index, write: None }))
                .collect(),
            // The engine may have placed some of them before a failed instantiation.
            filled: placed.keys().copied().collect(),
            applied: false,
        };
        let configured = Instance::new(store, module, imports)
            .map_err(error)
            .and_then(|instance| {
                if let Some(attachments) = &attachments {
                    attachments.configure(
                        module,
                        &mut store.as_store_mut(),
                        &instance,
                        &staged.memory,
                    )?;
                }
                Ok(instance)
            });
        staged.instance.attachments = attachments;
        match configured {
            Ok(instance) => {
                staged.instance.exports = instance.exports.clone();
                Ok(staged)
            }
            Err(failure) => {
                staged.rollback(store)?;
                Err(failure)
            }
        }
    }

    pub(crate) fn instance(&self) -> &BoundModule {
        &self.instance
    }

    /// Stages `function`, the module's function `index`, for `slot`. Existing image entries
    /// cannot be replaced. A slot the module's own element segment filled keeps that entry.
    pub(crate) fn bind_slot(
        &mut self,
        store: &mut impl AsStoreMut,
        slot: u32,
        index: u32,
        function: Function,
        fresh: &[Range<u64>],
    ) -> Result<(), RuntimeError> {
        if self.applied {
            return Err(error("cannot change an applied slot plan"));
        }
        if slot < 3 || !fresh.iter().any(|range| range.contains(&u64::from(slot))) {
            return Err(error("function slot is outside fresh reservation"));
        }
        let vacant = match self.slots.entry(slot) {
            Entry::Occupied(existing) => {
                if existing.get().index != index {
                    return Err(error("conflicting element/function alias"));
                }
                return Ok(());
            }
            Entry::Vacant(entry) => entry,
        };
        if !matches!(self.table.get(store, slot), Some(Value::FuncRef(None))) {
            return Err(error("function slot is occupied or out of bounds"));
        }
        self.filled.try_reserve(1).map_err(error)?;
        vacant.insert(StagedSlot {
            index,
            write: Some(function),
        });
        Ok(())
    }

    /// The runtime follows imported aliases to concrete definitions after every
    /// cyclic instance exists. Never publish a forwarding function as an alias's
    /// element/GOT target: that could forward back into itself.
    pub(crate) fn resolve_aliases(&mut self, aliases: &BTreeMap<u32, Function>) {
        debug_assert!(!self.applied);
        for slot in self.slots.values_mut() {
            if let Some(function) = aliases.get(&slot.index) {
                slot.write = Some(function.clone());
            }
        }
    }

    /// Fills the staged slots: table writes only, with no awaits and no guest calls.
    pub(crate) fn apply(&mut self, store: &mut impl AsStoreMut) -> Result<(), RuntimeError> {
        if self.applied {
            return Err(error("staged module already applied"));
        }
        self.applied = true;
        // Both placed.keys() and slots are sorted and unique. Scan only the original
        // prefix. A slot appended by this loop cannot occur again in the same pass.
        let placed = self.filled.len();
        let mut next = 0;
        for (index, slot) in &self.slots {
            let Some(function) = &slot.write else {
                continue;
            };
            self.table
                .set(store, *index, Value::FuncRef(Some(function.clone())))?;
            while next < placed && self.filled[next] < *index {
                next += 1;
            }
            if next == placed || self.filled[next] != *index {
                self.filled.push(*index);
            }
        }
        Ok(())
    }

    /// Empties this module's slots and zeroes what its own code initialized, the linker's
    /// once flag included, so that a later module in the same range initializes again. Old
    /// image instances and their slots were never modified.
    pub(crate) fn rollback(&mut self, store: &mut impl AsStoreMut) -> Result<(), RuntimeError> {
        while let Some(&index) = self.filled.last() {
            if index < self.table.size(&*store) {
                self.table.set(store, index, Value::FuncRef(None))?;
            }
            self.filled.pop();
        }
        let zero = [0; 4096];
        for range in &self.fresh_memory {
            let mut address = range.start;
            while address < range.end {
                let count = (range.end - address).min(zero.len() as u64);
                self.memory
                    .view(&*store)
                    .write(address, &zero[..count as usize])
                    .map_err(error)?;
                address += count;
            }
        }
        self.applied = false;
        if let Some(attachments) = &self.instance.attachments {
            attachments.deactivate(&mut store.as_store_mut());
        }
        Ok(())
    }

    /// Called only after the mm-wide coordinator has completed publication in every store.
    pub(crate) fn publish(self) -> Result<BoundModule, RuntimeError> {
        if !self.applied {
            return Err(error("staged module was not applied"));
        }
        Ok(self.instance)
    }
}

/// A side module lives in its address space's one memory and its store's one function table.
fn check_imports(
    module: &Module,
    imports: &Imports,
    memory: &Memory,
    table: &Table,
) -> Result<(), RuntimeError> {
    let (mut memories, mut tables) = (0, 0);
    for import in module.imports() {
        let given = imports.get_export(import.module(), import.name());
        match import.ty() {
            wasmer::ExternType::Memory(_) => {
                memories += 1;
                if given != Some(wasmer::Extern::Memory(memory.clone())) {
                    return Err(error(
                        "side module memory differs from address-space memory",
                    ));
                }
            }
            wasmer::ExternType::Table(_) => {
                tables += 1;
                if given != Some(wasmer::Extern::Table(table.clone())) {
                    return Err(error("side module imports a different function table"));
                }
            }
            _ => {}
        }
    }
    match (memories, tables) {
        (1, 0 | 1) => Ok(()),
        (1, _) => Err(error("side module imports multiple function tables")),
        _ => Err(error("side module must import the address-space memory")),
    }
}

#[cfg(all(test, feature = "engine-tests"))]
#[test]
fn mixed_alias_slots_rollback_in_order_after_partial_apply() {
    use crate::tests::library::Thread;

    let engine = wasmer::Engine::default();
    let mut thread = Thread::new(&engine, None);
    let source = wat::parse_str(
        r#"(module
          (import "env" "memory" (memory 1 4 shared))
          (import "env" "__indirect_function_table" (table 3 funcref))
          (func $a)
          (func (export "b"))
          (elem (i32.const 4) func $a)
          (elem (i32.const 6) func $a))"#,
    )
    .unwrap();
    let module = Module::new(&engine, source).unwrap();
    let reservation = 3..8;
    let fresh = std::slice::from_ref(&reservation);
    let store = &mut thread.store;
    let mut staged = StagedExports::instantiate(
        store,
        &module,
        &mut thread.imports,
        thread.memory.clone(),
        thread.table.clone(),
        &[],
        fresh,
        &BTreeMap::from([(4, 0), (6, 0)]),
        None,
    )
    .unwrap();
    let b = staged.instance().exports.get_function("b").unwrap().clone();
    for slot in [7, 5, 3] {
        staged.bind_slot(store, slot, 1, b.clone(), fresh).unwrap();
    }
    staged.resolve_aliases(&BTreeMap::from([(0, b.clone())]));
    // Inject a write beyond the table to fail after the mixed successful writes.
    staged.slots.insert(
        8,
        StagedSlot {
            index: 1,
            write: Some(b),
        },
    );
    assert!(staged.apply(store).is_err());
    assert_eq!(staged.filled, [4, 6, 3, 5, 7]);
    assert!(staged.apply(store).is_err());
    staged.rollback(store).unwrap();
    for slot in 3..8 {
        assert!(matches!(
            thread.table.get(store, slot),
            Some(Value::FuncRef(None))
        ));
    }
}

#[cfg(all(test, feature = "engine-tests"))]
#[test]
fn duplicate_claims_keep_the_first_function_until_an_alias_rebinds_both_slots() {
    use crate::tests::library::{self, BASE, SLOT, Thread};

    let engine = wasmer::Engine::default();
    let module = Module::new(&engine, library::source()).unwrap();
    for rewrite in [false, true] {
        let mut thread = Thread::new(&engine, None);
        let store = &mut thread.store;
        let reservation = u64::from(SLOT)..u64::from(SLOT) + 2;
        let fresh = std::slice::from_ref(&reservation);
        let data = u64::from(BASE)..u64::from(BASE) + 16;
        let mut staged = StagedExports::instantiate(
            store,
            &module,
            &mut thread.imports,
            thread.memory.clone(),
            thread.table.clone(),
            std::slice::from_ref(&data),
            fresh,
            &BTreeMap::from([(SLOT, 0)]),
            None,
        )
        .unwrap();
        let original = staged.instance().exports.get_function("f").unwrap().clone();
        let other = Function::new_typed(store, || 77_i32);
        staged
            .bind_slot(store, SLOT + 1, 0, original, fresh)
            .unwrap();
        for slot in [SLOT, SLOT + 1] {
            staged
                .bind_slot(store, slot, 0, other.clone(), fresh)
                .unwrap();
            assert!(
                staged
                    .bind_slot(store, slot, 1, other.clone(), fresh)
                    .is_err()
            );
        }
        if rewrite {
            staged.resolve_aliases(&BTreeMap::from([(0, other)]));
        }
        assert!(matches!(
            thread.table.get(store, SLOT + 1),
            Some(Value::FuncRef(None))
        ));
        staged.apply(store).unwrap();
        assert_eq!(staged.filled, [SLOT, SLOT + 1]);
        for slot in [SLOT, SLOT + 1] {
            let Some(Value::FuncRef(Some(function))) = thread.table.get(store, slot) else {
                panic!("expected a bound slot");
            };
            let value = function.call(store, &[]).unwrap()[0].unwrap_i32();
            assert_eq!(value, if rewrite { 77 } else { 42 });
        }
        staged.rollback(store).unwrap();
        for slot in [SLOT, SLOT + 1] {
            assert!(matches!(
                thread.table.get(store, slot),
                Some(Value::FuncRef(None))
            ));
        }
    }
}
