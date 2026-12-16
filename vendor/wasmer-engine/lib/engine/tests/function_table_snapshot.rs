//! Unit, multi-instance `dlopen` simulation, cross-`Store` fork, inline `VMContext` fixed-table
//! cache, store budget leak, and adversarial safety tests for `CHK-03` (`FunctionTableSnapshot`).

#![cfg(all(feature = "sys", feature = "cranelift"))]

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use wasmer_compiler::{BaseTunables, Tunables};
use wasmer_compiler_cranelift::Cranelift;
use wasmer_engine::sys::{NativeEngineExt, Target};
use wasmer_engine::{
    Engine, ExternRef, Function, FunctionEnv, FunctionEnvMut, FunctionIndex, FunctionTableEntry,
    FunctionTableSnapshot, Global, Instance, Memory, MemoryType, Module, Store, SymbolicFuncRef,
    Table, TableType, Type, Value, imports,
};
use wasmer_types::{Features, MemoryError, MemoryStyle, TableStyle};
use wasmer_vm::{VMMemoryDefinition, VMTable, VMTableDefinition};

fn make_engine() -> Engine {
    let compiler = Cranelift::default();
    let mut features = Features::default();
    features.simd = true;
    features.reference_types = true;
    features.bulk_memory = true;
    Engine::new(Box::new(compiler), Target::default(), features)
}

/// Custom `Tunables` wrapper imposing a strict per-`Store` `max_table_elements` cap so we can
/// verify that repeated `table.grow` + `restore_function_table` cycles never leak budget (`EC-02`).
struct CappedTableTunables {
    base: BaseTunables,
    max_elements: u32,
}

impl Tunables for CappedTableTunables {
    fn memory_style(&self, memory: &MemoryType) -> MemoryStyle {
        self.base.memory_style(memory)
    }

    fn table_style(&self, table: &TableType) -> TableStyle {
        self.base.table_style(table)
    }

    fn create_host_memory(
        &self,
        ty: &MemoryType,
        style: &MemoryStyle,
    ) -> Result<wasmer_vm::VMMemory, MemoryError> {
        self.base.create_host_memory(ty, style)
    }

    unsafe fn create_vm_memory(
        &self,
        ty: &MemoryType,
        style: &MemoryStyle,
        vm_definition_location: std::ptr::NonNull<VMMemoryDefinition>,
    ) -> Result<wasmer_vm::VMMemory, MemoryError> {
        unsafe { self.base.create_vm_memory(ty, style, vm_definition_location) }
    }

    fn create_host_table(&self, ty: &TableType, style: &TableStyle) -> Result<VMTable, String> {
        self.base.create_host_table(ty, style)
    }

    unsafe fn create_vm_table(
        &self,
        ty: &TableType,
        style: &TableStyle,
        vm_definition_location: std::ptr::NonNull<VMTableDefinition>,
    ) -> Result<VMTable, String> {
        unsafe { self.base.create_vm_table(ty, style, vm_definition_location) }
    }

    fn max_table_elements(&self) -> u32 {
        self.max_elements
    }
}

fn main_module_wasm() -> Vec<u8> {
    wat::parse_str(
        r#"
        (module
          (type $unary (func (param i32) (result i32)))
          (import "env" "memory" (memory 1 4))
          (import "env" "__indirect_function_table" (table 4 funcref))
          (import "env" "host_bonus" (func $host_bonus (type $unary)))

          (func $main_add_mem (type $unary) (param $x i32) (result i32)
            (local $next i32)
            (local.set $next
              (i32.add (i32.load (i32.const 0)) (i32.add (local.get $x) (i32.const 10))))
            (i32.store (i32.const 0) (local.get $next))
            (local.get $next))

          (func $main_mul_mem (type $unary) (param $x i32) (result i32)
            (local $next i32)
            (local.set $next
              (i32.add (i32.mul (i32.load (i32.const 0)) (i32.const 2)) (local.get $x)))
            (i32.store (i32.const 0) (local.get $next))
            (local.get $next))

          (func (export "main_alt") (type $unary) (param $x i32) (result i32)
            (i32.sub (local.get $x) (i32.const 777)))

          (func (export "dispatch_chain")
            (param $x i32) (param $s0 i32) (param $s1 i32) (param $s2 i32) (result i32)
            (local $v i32)
            (local.set $v (call_indirect (type $unary) (local.get $x) (local.get $s0)))
            (local.set $v (call_indirect (type $unary) (local.get $v) (local.get $s1)))
            (call_indirect (type $unary) (local.get $v) (local.get $s2)))

          (elem (i32.const 0) func $main_add_mem $main_mul_mem $host_bonus)
        )
        "#,
    )
    .expect("parse main WAT")
}

fn side_module_wasm() -> Vec<u8> {
    wat::parse_str(
        r#"
        (module
          (type $unary (func (param i32) (result i32)))
          (import "env" "memory" (memory 1 4))
          (import "env" "__indirect_function_table" (table 4 funcref))
          (import "env" "__table_base" (global $tbase i32))

          ;; Calls back into main's slot 0 (`$main_add_mem`) via shared `__indirect_function_table`!
          (func $side_affine_callback (type $unary) (param $x i32) (result i32)
            (local $acc i32)
            (local $cb i32)
            (local.set $acc
              (i32.add (i32.load (i32.const 4))
                       (i32.add (i32.mul (local.get $x) (i32.const 3)) (i32.const 7))))
            (i32.store (i32.const 4) (local.get $acc))
            (local.set $cb (call_indirect (type $unary) (local.get $x) (i32.const 0)))
            (i32.add (local.get $acc) (local.get $cb)))

          (func $side_xor_mem (type $unary) (param $x i32) (result i32)
            (local $v i32)
            (local.set $v (i32.xor (local.get $x) (i32.const 0x55aa)))
            (i32.store (i32.const 8) (local.get $v))
            (local.get $v))

          (func (export "side_dynamic_export") (type $unary) (param $x i32) (result i32)
            (i32.add (local.get $x) (i32.const 42)))

          (elem (global.get $tbase) func $side_affine_callback $side_xor_mem)
        )
        "#,
    )
    .expect("parse side WAT")
}

#[test]
fn chk03_multi_instance_dlopen_table_grow_rewind_and_cross_store_fork() {
    let engine = make_engine();
    let main_wasm = main_module_wasm();
    let side_wasm = side_module_wasm();

    let mut store_a = Store::new(engine.clone());
    let main_mod = Module::new(&store_a, &main_wasm).unwrap();
    let side_mod = Module::new(&store_a, &side_wasm).unwrap();

    let host_hits_a = Arc::new(AtomicUsize::new(0));
    let env_a = FunctionEnv::new(&mut store_a, (host_hits_a.clone(), 100i32));
    let host_bonus_a = Function::new_typed_with_env(
        &mut store_a,
        &env_a,
        |fe: FunctionEnvMut<(Arc<AtomicUsize>, i32)>, x: i32| -> i32 {
            fe.data().0.fetch_add(1, Ordering::SeqCst);
            x + fe.data().1
        },
    );

    let mem_a = Memory::new(&mut store_a, MemoryType::new(1, Some(4), false).unwrap()).unwrap();
    let tbl_a = Table::new(
        &mut store_a,
        TableType::new(Type::FuncRef, 4, None),
        Value::FuncRef(None),
    )
    .unwrap();

    let main_inst_a = Instance::new(
        &mut store_a,
        &main_mod,
        &imports! {
            "env" => {
                "memory" => mem_a.clone(),
                "__indirect_function_table" => tbl_a.clone(),
                "host_bonus" => host_bonus_a,
            }
        },
    )
    .unwrap();

    // Simulate `dlopen`: grow shared `__indirect_function_table` from 4 -> 8 slots, instantiate
    // side module relocated at `__table_base = 4`, and bind an extra dynamic export into slot 6.
    let prev_sz = tbl_a.grow(&mut store_a, 4, Value::FuncRef(None)).unwrap();
    assert_eq!(prev_sz, 4);
    assert_eq!(tbl_a.size(&store_a), 8);

    let tbase_a = Global::new(&mut store_a, Value::I32(4)).unwrap();
    let side_inst_a = Instance::new(
        &mut store_a,
        &side_mod,
        &imports! {
            "env" => {
                "memory" => mem_a.clone(),
                "__indirect_function_table" => tbl_a.clone(),
                "__table_base" => tbase_a,
            }
        },
    )
    .unwrap();

    let side_dyn_fn = side_inst_a
        .exports
        .get_function("side_dynamic_export")
        .unwrap()
        .clone();
    tbl_a
        .set(&mut store_a, 6, Value::FuncRef(Some(side_dyn_fn)))
        .unwrap();

    let dispatch_a = main_inst_a
        .exports
        .get_typed_function::<(i32, i32, i32, i32), i32>(&store_a, "dispatch_chain")
        .unwrap();

    // Warm up shared memory and cross-module indirect calls before taking checkpoint S1.
    let warm_res = dispatch_a.call(&mut store_a, 5, 0, 4, 2).unwrap();
    assert!(warm_res > 100);
    assert_eq!(host_hits_a.load(Ordering::SeqCst), 1);

    // Capture S1 (memory + symbolic multi-instance function table snapshot across `[main, side]`).
    let mut mem_snap = vec![0u8; 65536];
    mem_a.view(&store_a).read(0, &mut mem_snap).unwrap();

    let table_snap = tbl_a
        .snapshot_function_table(&store_a, &[&main_inst_a, &side_inst_a])
        .expect("CHK-03 multi-instance snapshot");
    assert_eq!(table_snap.table_size(), 8);
    assert_eq!(table_snap.instance_count(), 2);
    // Populated slots: 0, 1, 2 (main + imported host_bonus) and 4, 5, 6 (side); slots 3 & 7 null.
    assert_eq!(table_snap.len(), 6);
    assert!(!table_snap.is_empty());
    assert!(
        table_snap
            .entries()
            .iter()
            .any(|e| e.slot_index == 2 && e.target.instance_ordinal == 0),
        "imported host function in slot 2 must map symbolically to main instance ordinal 0"
    );
    assert!(
        table_snap
            .entries()
            .iter()
            .any(|e| e.slot_index == 4 && e.target.instance_ordinal == 1),
        "dlopen side-module function in slot 4 must map symbolically to side instance ordinal 1"
    );

    // Mutate and grow the table further (8 -> 14 slots) and overwrite slots 0, 2, 4, 6, 11!
    tbl_a.grow(&mut store_a, 6, Value::FuncRef(None)).unwrap();
    assert_eq!(tbl_a.size(&store_a), 14);
    let main_alt = main_inst_a
        .exports
        .get_function("main_alt")
        .unwrap()
        .clone();
    for slot in [0u32, 2, 4, 6, 11] {
        tbl_a
            .set(&mut store_a, slot, Value::FuncRef(Some(main_alt.clone())))
            .unwrap();
    }
    let mutated_res = dispatch_a.call(&mut store_a, 9, 4, 6, 2).unwrap();

    // 1) In-place rewind back to S1: must shrink table 14 -> 8, restore all slots, and replay!
    mem_a.view(&store_a).write(0, &mem_snap).unwrap();
    tbl_a
        .restore_function_table(&mut store_a, &[&main_inst_a, &side_inst_a], &table_snap)
        .expect("in-place table rewind");
    assert_eq!(
        tbl_a.size(&store_a),
        8,
        "table must shrink back from 14 to 8"
    );
    assert!(
        tbl_a.get(&mut store_a, 8).is_none(),
        "post-snapshot grown slots must be truncated"
    );
    assert!(matches!(
        tbl_a.get(&mut store_a, 3),
        Some(Value::FuncRef(None))
    ));
    assert!(matches!(
        tbl_a.get(&mut store_a, 7),
        Some(Value::FuncRef(None))
    ));

    let expected_s1_next = dispatch_a.call(&mut store_a, 9, 4, 6, 2).unwrap();
    assert_ne!(
        expected_s1_next, mutated_res,
        "rewound table must not execute overwritten main_alt bindings"
    );
    let mut expected_mem_after = vec![0u8; 64];
    mem_a
        .view(&store_a)
        .read(0, &mut expected_mem_after)
        .unwrap();

    // Also create a snapshot from a short-lived Store and DROP that Store completely before
    // restoring onto Store B on another thread, proving zero dangling `VMFuncRef` pointers!
    let snap_from_dropped_store = {
        let mut ephemeral_store = Store::new(engine.clone());
        let ep_env = FunctionEnv::new(&mut ephemeral_store, ());
        let ep_bonus =
            Function::new_typed_with_env(&mut ephemeral_store, &ep_env, |_: FunctionEnvMut<()>, x: i32| {
                x + 100
            });
        let ep_mem =
            Memory::new(&mut ephemeral_store, MemoryType::new(1, Some(4), false).unwrap()).unwrap();
        let ep_tbl = Table::new(
            &mut ephemeral_store,
            TableType::new(Type::FuncRef, 4, None),
            Value::FuncRef(None),
        )
        .unwrap();
        let ep_main = Instance::new(
            &mut ephemeral_store,
            &main_mod,
            &imports! {
                "env" => {
                    "memory" => ep_mem.clone(),
                    "__indirect_function_table" => ep_tbl.clone(),
                    "host_bonus" => ep_bonus,
                }
            },
        )
        .unwrap();
        ep_tbl
            .grow(&mut ephemeral_store, 4, Value::FuncRef(None))
            .unwrap();
        let ep_tbase = Global::new(&mut ephemeral_store, Value::I32(4)).unwrap();
        let ep_side = Instance::new(
            &mut ephemeral_store,
            &side_mod,
            &imports! {
                "env" => {
                    "memory" => ep_mem,
                    "__indirect_function_table" => ep_tbl.clone(),
                    "__table_base" => ep_tbase,
                }
            },
        )
        .unwrap();
        let ep_dyn = ep_side
            .exports
            .get_function("side_dynamic_export")
            .unwrap()
            .clone();
        ep_tbl
            .set(&mut ephemeral_store, 6, Value::FuncRef(Some(ep_dyn)))
            .unwrap();
        ep_tbl
            .snapshot_function_table(&ephemeral_store, &[&ep_main, &ep_side])
            .unwrap()
    };
    assert_eq!(snap_from_dropped_store, table_snap);

    // 2) Cross-Store, Cross-Thread Fork onto fresh `[main_inst_b, side_inst_b]`!
    let hits_before_fork = host_hits_a.load(Ordering::SeqCst);
    let engine_b = engine.clone();
    let main_mod_b = main_mod.clone();
    let side_mod_b = side_mod.clone();
    let (fork_res, fork_mem_after, fork_host_hits) = std::thread::spawn(move || {
        let mut store_b = Store::new(engine_b);
        let host_hits_b = Arc::new(AtomicUsize::new(0));
        let env_b = FunctionEnv::new(&mut store_b, (host_hits_b.clone(), 100i32));
        let host_bonus_b = Function::new_typed_with_env(
            &mut store_b,
            &env_b,
            |fe: FunctionEnvMut<(Arc<AtomicUsize>, i32)>, x: i32| -> i32 {
                fe.data().0.fetch_add(1, Ordering::SeqCst);
                x + fe.data().1
            },
        );
        let mem_b = Memory::new(&mut store_b, MemoryType::new(1, Some(4), false).unwrap()).unwrap();
        // Start `tbl_b` at size 6 (just enough for side module's active elem at 4..6) so
        // `restore_function_table` MUST grow `tbl_b` from 6 -> 8 AND bind dynamic slot 6!
        let tbl_b = Table::new(
            &mut store_b,
            TableType::new(Type::FuncRef, 6, None),
            Value::FuncRef(None),
        )
        .unwrap();
        let main_inst_b = Instance::new(
            &mut store_b,
            &main_mod_b,
            &imports! {
                "env" => {
                    "memory" => mem_b.clone(),
                    "__indirect_function_table" => tbl_b.clone(),
                    "host_bonus" => host_bonus_b,
                }
            },
        )
        .unwrap();
        let tbase_b = Global::new(&mut store_b, Value::I32(4)).unwrap();
        let side_inst_b = Instance::new(
            &mut store_b,
            &side_mod_b,
            &imports! {
                "env" => {
                    "memory" => mem_b.clone(),
                    "__indirect_function_table" => tbl_b.clone(),
                    "__table_base" => tbase_b,
                }
            },
        )
        .unwrap();

        mem_b.view(&store_b).write(0, &mem_snap).unwrap();
        tbl_b
            .restore_function_table(
                &mut store_b,
                &[&main_inst_b, &side_inst_b],
                &snap_from_dropped_store,
            )
            .expect("cross-store restore from dropped-store snapshot");
        assert_eq!(tbl_b.size(&store_b), 8, "tbl_b must grow from 6 to 8");

        let dispatch_b = main_inst_b
            .exports
            .get_typed_function::<(i32, i32, i32, i32), i32>(&store_b, "dispatch_chain")
            .unwrap();
        let res = dispatch_b.call(&mut store_b, 9, 4, 6, 2).unwrap();
        let mut mem_after = vec![0u8; 64];
        mem_b.view(&store_b).read(0, &mut mem_after).unwrap();
        (res, mem_after, host_hits_b.load(Ordering::SeqCst))
    })
    .join()
    .unwrap();

    assert_eq!(
        fork_res, expected_s1_next,
        "cross-store forked indirect call chain must match S1 bit-for-bit"
    );
    assert_eq!(
        fork_mem_after, expected_mem_after,
        "cross-store forked linear memory mutations must land in Store B's memory"
    );
    assert_eq!(
        fork_host_hits, 1,
        "imported host FuncRef in table must dispatch to Store B's host environment"
    );
    assert_eq!(
        host_hits_a.load(Ordering::SeqCst),
        hits_before_fork,
        "Store A's host environment must never be touched by Store B"
    );
}

#[test]
fn chk03_fixed_size_exported_table_syncs_inline_vmctx_cache_and_grow_rewind_never_leaks_budget() {
    // Part A: Local fixed-size exported funcref table `(table (export "fixed_tbl") 3 3 funcref)`
    // compiles `call_indirect` against `VMContext`'s inline `fixed_funcref_anyfuncs` cache.
    let fixed_wasm = wat::parse_str(
        r#"
        (module
          (type $unary (func (param i32) (result i32)))
          (table (export "fixed_tbl") 3 3 funcref)
          (func $f10 (export "f10") (type $unary) (param $x i32) (result i32)
            (i32.add (local.get $x) (i32.const 10)))
          (func $f200 (export "f200") (type $unary) (param $x i32) (result i32)
            (i32.add (local.get $x) (i32.const 200)))
          (func (export "call_slot") (param $slot i32) (param $x i32) (result i32)
            (call_indirect (type $unary) (local.get $x) (local.get $slot)))
          (elem (i32.const 0) func $f10 $f200)
        )
        "#,
    )
    .unwrap();

    let engine = make_engine();
    let mut store = Store::new(engine.clone());
    let fixed_mod = Module::new(&store, &fixed_wasm).unwrap();
    let fixed_inst = Instance::new(&mut store, &fixed_mod, &imports! {}).unwrap();
    let fixed_tbl = fixed_inst.exports.get_table("fixed_tbl").unwrap().clone();
    let call_slot = fixed_inst
        .exports
        .get_typed_function::<(i32, i32), i32>(&store, "call_slot")
        .unwrap();

    assert_eq!(call_slot.call(&mut store, 0, 5).unwrap(), 15);
    let fixed_snap = fixed_tbl
        .snapshot_function_table(&store, &[&fixed_inst])
        .unwrap();
    assert_eq!(fixed_snap.table_size(), 3);
    assert_eq!(fixed_snap.len(), 2);

    // Swap slot 0 to `$f200` and populate slot 2, then rewind and verify `call_indirect` sees `$f10`!
    let f200 = fixed_inst.exports.get_function("f200").unwrap().clone();
    fixed_tbl
        .set(&mut store, 0, Value::FuncRef(Some(f200.clone())))
        .unwrap();
    fixed_tbl
        .set(&mut store, 2, Value::FuncRef(Some(f200)))
        .unwrap();
    assert_eq!(call_slot.call(&mut store, 0, 5).unwrap(), 205);
    assert_eq!(call_slot.call(&mut store, 2, 5).unwrap(), 205);

    fixed_tbl
        .restore_function_table(&mut store, &[&fixed_inst], &fixed_snap)
        .unwrap();
    assert_eq!(
        call_slot.call(&mut store, 0, 5).unwrap(),
        15,
        "inline VMContext fixed_funcref_anyfuncs cache must be restored"
    );
    assert!(
        call_slot.call(&mut store, 2, 5).is_err(),
        "cleared slot 2 in inline VMContext cache must trap as null funcref"
    );

    // Part B: Tight per-Store `max_table_elements = 64` budget check across 200 grow+rewind cycles.
    let target = Target::default();
    let tunables = CappedTableTunables {
        base: BaseTunables::new(),
        max_elements: 64,
    };
    let mut features = Features::default();
    features.reference_types = true;
    let mut capped_engine = Engine::new(Box::new(Cranelift::default()), target, features);
    capped_engine.set_tunables(tunables);

    let mut capped_store = Store::new(capped_engine);
    let mod_c = Module::new(&capped_store, &fixed_wasm).unwrap();
    // `fixed_inst` uses 3 elements; `grow_tbl` starts with 8 elements (11 / 64 used).
    let inst_c = Instance::new(&mut capped_store, &mod_c, &imports! {}).unwrap();
    let grow_tbl = Table::new(
        &mut capped_store,
        TableType::new(Type::FuncRef, 8, None),
        Value::FuncRef(None),
    )
    .unwrap();
    let f10_c = inst_c.exports.get_function("f10").unwrap().clone();
    grow_tbl
        .set(&mut capped_store, 0, Value::FuncRef(Some(f10_c.clone())))
        .unwrap();
    let base_snap = grow_tbl
        .snapshot_function_table(&capped_store, &[&inst_c])
        .unwrap();

    // 200 * 32 = 6,400 grown elements inside a 64-element Store cap!
    for _ in 0..200 {
        grow_tbl
            .grow(&mut capped_store, 32, Value::FuncRef(Some(f10_c.clone())))
            .expect("grow +32 within 64-element cap");
        assert_eq!(grow_tbl.size(&capped_store), 40);
        grow_tbl
            .restore_function_table(&mut capped_store, &[&inst_c], &base_snap)
            .expect("restore back to 8 must credit 32 elements back to StoreObjects");
        assert_eq!(grow_tbl.size(&capped_store), 8);
    }
}

#[test]
fn chk03_adversarial_safety_rejects_wrong_store_externref_unowned_and_mismatched_groups() {
    let engine = make_engine();
    let mut store1 = Store::new(engine.clone());
    let mut store2 = Store::new(engine.clone());

    let wasm_2fn = wat::parse_str(
        r#"
        (module
          (table (export "tbl") 4 funcref)
          (func $a (export "a") (result i32) (i32.const 1))
          (func $b (export "b") (result i32) (i32.const 2))
          (elem (i32.const 0) func $a $b)
        )
        "#,
    )
    .unwrap();
    let wasm_3fn = wat::parse_str(
        r#"
        (module
          (func (export "a") (result i32) (i32.const 1))
          (func (export "b") (result i32) (i32.const 2))
          (func (export "c") (result i32) (i32.const 3))
        )
        "#,
    )
    .unwrap();

    let mod_2fn = Module::new(&store1, &wasm_2fn).unwrap();
    let mod_3fn = Module::new(&store1, &wasm_3fn).unwrap();

    let inst1 = Instance::new(&mut store1, &mod_2fn, &imports! {}).unwrap();
    let inst1_3fn = Instance::new(&mut store1, &mod_3fn, &imports! {}).unwrap();
    let tbl1 = inst1.exports.get_table("tbl").unwrap().clone();

    let inst2 = Instance::new(&mut store2, &mod_2fn, &imports! {}).unwrap();

    let snap1 = tbl1.snapshot_function_table(&store1, &[&inst1]).unwrap();

    // 1) Wrong Store checks (Table or Instance from another Store must never panic).
    assert!(tbl1.snapshot_function_table(&store2, &[&inst2]).is_err());
    assert!(tbl1.snapshot_function_table(&store1, &[&inst2]).is_err());
    assert!(
        tbl1.restore_function_table(&mut store2, &[&inst2], &snap1)
            .is_err()
    );
    assert!(
        tbl1.restore_function_table(&mut store1, &[&inst2], &snap1)
            .is_err()
    );

    // 2) ExternRef table rejection on both snapshot and restore.
    let ext_tbl = Table::new(
        &mut store1,
        TableType::new(Type::ExternRef, 4, None),
        Value::ExternRef(None),
    )
    .unwrap();
    let ext_val = ExternRef::new(&mut store1, 123u32);
    ext_tbl
        .set(&mut store1, 0, Value::ExternRef(Some(ext_val)))
        .unwrap();
    let err_ext_snap = ext_tbl
        .snapshot_function_table(&store1, &[&inst1])
        .unwrap_err();
    assert!(
        err_ext_snap.contains("funcref"),
        "unexpected error: {err_ext_snap}"
    );
    assert!(
        ext_tbl
            .restore_function_table(&mut store1, &[&inst1], &snap1)
            .is_err()
    );

    // 3) Mismatched instance group length & function count rejection (leaves target untouched!).
    assert!(
        tbl1.restore_function_table(&mut store1, &[], &snap1)
            .is_err()
    );
    assert!(
        tbl1.restore_function_table(&mut store1, &[&inst1, &inst1_3fn], &snap1)
            .is_err()
    );
    let err_cnt = tbl1
        .restore_function_table(&mut store1, &[&inst1_3fn], &snap1)
        .unwrap_err();
    assert!(
        err_cnt.contains("function count mismatch"),
        "unexpected error: {err_cnt}"
    );
    // Verify `tbl1` slot 0 is still intact after rejected restores!
    let f0 = tbl1
        .get_typed_function::<(), i32>(&mut store1, 0)
        .unwrap();
    assert_eq!(f0.call(&mut store1).unwrap(), 1);

    // 4) Unowned external host FuncRef rejection.
    let unowned_host_fn = Function::new_typed(&mut store1, || -> i32 { 999 });
    tbl1.set(&mut store1, 3, Value::FuncRef(Some(unowned_host_fn)))
        .unwrap();
    let err_unowned = tbl1
        .snapshot_function_table(&store1, &[&inst1])
        .unwrap_err();
    assert!(
        err_unowned.contains("external FuncRef"),
        "unexpected error: {err_unowned}"
    );
    // Cleanly restore `tbl1` back to `snap1` (clears unowned slot 3 back to None!).
    tbl1.restore_function_table(&mut store1, &[&inst1], &snap1)
        .unwrap();
    assert!(matches!(
        tbl1.get(&mut store1, 3),
        Some(Value::FuncRef(None))
    ));

    // 5) Out-of-bounds / forged `FunctionTableSnapshot::from_parts` & target table min/max bounds.
    assert!(
        FunctionTableSnapshot::from_parts(
            4,
            vec![(0, 2)].into_boxed_slice(),
            vec![FunctionTableEntry {
                slot_index: 4, // out of bounds for table_size=4
                target: SymbolicFuncRef {
                    instance_ordinal: 0,
                    function_index: FunctionIndex::from_u32(0),
                },
            }]
            .into_boxed_slice(),
        )
        .is_err()
    );
    assert!(
        FunctionTableSnapshot::from_parts(
            4,
            vec![(0, 2)].into_boxed_slice(),
            vec![FunctionTableEntry {
                slot_index: 0,
                target: SymbolicFuncRef {
                    instance_ordinal: 1, // out-of-bounds instance ordinal
                    function_index: FunctionIndex::from_u32(0),
                },
            }]
            .into_boxed_slice(),
        )
        .is_err()
    );
    assert!(
        FunctionTableSnapshot::from_parts(
            4,
            vec![(0, 2)].into_boxed_slice(),
            vec![FunctionTableEntry {
                slot_index: 0,
                target: SymbolicFuncRef {
                    instance_ordinal: 0,
                    function_index: FunctionIndex::from_u32(2), // out-of-bounds function index
                },
            }]
            .into_boxed_slice(),
        )
        .is_err()
    );
    assert!(
        FunctionTableSnapshot::from_parts(
            4,
            vec![(0, 2)].into_boxed_slice(),
            vec![
                FunctionTableEntry {
                    slot_index: 1,
                    target: SymbolicFuncRef {
                        instance_ordinal: 0,
                        function_index: FunctionIndex::from_u32(0),
                    },
                },
                FunctionTableEntry {
                    slot_index: 1, // duplicate / non-ascending slot
                    target: SymbolicFuncRef {
                        instance_ordinal: 0,
                        function_index: FunctionIndex::from_u32(1),
                    },
                },
            ]
            .into_boxed_slice(),
        )
        .is_err()
    );

    // Target table maximum exceeded (snap size 4 > max 2) & minimum violated (snap size 4 < min 8).
    let max2_tbl = Table::new(
        &mut store1,
        TableType::new(Type::FuncRef, 2, Some(2)),
        Value::FuncRef(None),
    )
    .unwrap();
    assert!(
        max2_tbl
            .restore_function_table(&mut store1, &[&inst1], &snap1)
            .is_err()
    );
    let min8_tbl = Table::new(
        &mut store1,
        TableType::new(Type::FuncRef, 8, None),
        Value::FuncRef(None),
    )
    .unwrap();
    assert!(
        min8_tbl
            .restore_function_table(&mut store1, &[&inst1], &snap1)
            .is_err()
    );
}
