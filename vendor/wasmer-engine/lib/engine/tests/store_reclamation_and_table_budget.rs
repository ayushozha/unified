//! Integration and adversarial memory-safety tests for `ENG-16` & `ENG-14`:
//! - Generational `StoreArena` freelist & refcount-tracked `StoreHandle` slot reclamation (`EC-03`)
//! - Configurable `BaseTunables` / `Store` dynamic table-element budgets & `>200` `12,816`-slot
//!   CPython-sized multi-instance scaling in a single `Store` (`EC-02`)
//! - Use-after-free & ABA prevention across surviving exports, cross-instance imports, shared
//!   `funcref` tables (`dlopen` + `CHK-03`/`CHK-04` unwind), standalone host functions in tables,
//!   and re-entrant host callbacks.

#![cfg(all(
    feature = "sys",
    feature = "wat",
    any(feature = "cranelift", feature = "singlepass", feature = "llvm")
))]

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use wasmer_compiler::BaseTunables;
use wasmer_engine::{
    AsStoreMut, AsStoreRef, Engine, ExternRef, Function, FunctionEnv, FunctionEnvMut, Global,
    Instance, Module, Store, Table, TableType, Type, Value, imports, sys::NativeEngineExt,
};

#[test]
fn default_store_scales_past_200_cpython_sized_12816_slot_instances_and_reclaims_cleanly() {
    let mut store = Store::default();
    assert!(
        store.max_table_elements() >= 8_388_608,
        "default Store max_table_elements ({}) must support multi-instance CPython pools out of the box",
        store.max_table_elements()
    );

    // Matches unmodified CPython 3.13's 12,816-slot growable `__indirect_function_table`.
    let wat = r#"
        (module
            (type $fn_ty (func (param i32) (result i32)))
            (table (export "__indirect_function_table") 12816 32768 funcref)
            (global $bias (mut i32) (i32.const 100))
            (func $worker (type $fn_ty)
                (i32.add (local.get 0) (global.get $bias)))
            (elem (i32.const 12815) $worker)
            (func (export "set_bias") (param i32)
                (global.set $bias (local.get 0)))
            (func (export "eval_last_slot") (param i32) (result i32)
                (call_indirect (type $fn_ty) (local.get 0) (i32.const 12815)))
        )
    "#;
    let module = Module::new(&store, wat).expect("compile 12,816-slot module");
    let imp = imports! {};

    // Instantiate 220 simultaneous 12,816-slot instances (2,819,520 elements > 2.8x old 1M cap!).
    let total_initial = 220usize;
    let mut instances = Vec::with_capacity(total_initial);
    for i in 0..total_initial {
        let inst = Instance::new(&mut store, &module, &imp)
            .unwrap_or_else(|e| panic!("failed at instance #{i}: {e}"));
        let set_bias = inst
            .exports
            .get_typed_function::<i32, ()>(&store, "set_bias")
            .unwrap();
        set_bias.call(&mut store, (i as i32) * 10).unwrap();
        instances.push(inst);
    }

    assert_eq!(
        store.table_elements_used(),
        (total_initial as u32) * 12_816
    );
    assert_eq!(store.object_stats().live_instances, total_initial);

    for (i, inst) in instances.iter().enumerate() {
        let eval = inst
            .exports
            .get_typed_function::<i32, i32>(&store, "eval_last_slot")
            .unwrap();
        assert_eq!(eval.call(&mut store, 7).unwrap(), 7 + (i as i32) * 10);
    }

    let peak_cap = store.object_stats().capacity_instances;
    assert_eq!(peak_cap, total_initial);

    // Drop 180 instances and reclaim: table budget and live counts must drop immediately!
    instances.truncate(40);
    let freed_slots = store.reclaim();
    assert!(freed_slots >= 180 * 4);
    let mid_stats = store.object_stats();
    assert_eq!(mid_stats.live_instances, 40);
    assert_eq!(mid_stats.live_tables, 40);
    assert_eq!(store.table_elements_used(), 40 * 12_816);

    // Allocate 120 more instances: must recycle the freelist slots without growing capacity!
    for i in 0..120 {
        let inst = Instance::new(&mut store, &module, &imp).unwrap();
        let eval = inst
            .exports
            .get_typed_function::<i32, i32>(&store, "eval_last_slot")
            .unwrap();
        assert_eq!(eval.call(&mut store, i).unwrap(), 100 + i);
        instances.push(inst);
    }
    let reused_stats = store.object_stats();
    assert_eq!(reused_stats.live_instances, 160);
    assert_eq!(
        reused_stats.capacity_instances, peak_cap,
        "freelist must recycle dropped slots without growing arena capacity"
    );

    // Drop everything and verify clean zero baseline.
    drop(instances);
    store.reclaim();
    let final_stats = store.object_stats();
    assert_eq!(final_stats.total_live_objects(), 0);
    assert_eq!(store.table_elements_used(), 0);
}

#[test]
fn explicit_basetunables_and_store_table_budgets_enforce_limits_without_orphan_leaks() {
    let tunables = BaseTunables::new().with_max_table_elements(30_000);
    let mut engine = Engine::default();
    engine.set_tunables(tunables);
    let mut store = Store::new(engine);
    assert_eq!(store.max_table_elements(), 30_000);

    let tag_decl = if cfg!(any(feature = "cranelift", feature = "llvm")) {
        "(tag $e (param i32))"
    } else {
        ""
    };
    let wat = format!(
        r#"
        (module
            (memory (export "mem") 1 2)
            (table (export "tbl") 12816 20000 funcref)
            (global (mut i32) (i32.const 42))
            {tag_decl}
            (func (export "ping") (result i32) (i32.const 1))
        )
    "#
    );
    let module = Module::new(&store, &wat).unwrap();
    let imp = imports! {};

    let inst1 = Instance::new(&mut store, &module, &imp).unwrap();
    let inst2 = Instance::new(&mut store, &module, &imp).unwrap();
    assert_eq!(store.table_elements_used(), 25_632);
    let stats_before_fail = store.object_stats();

    // 3rd instance requires 12,816 > 4,368 remaining room: must fail cleanly with zero orphans!
    let err = Instance::new(&mut store, &module, &imp).unwrap_err();
    assert!(
        err.to_string().contains("exceed the room left in the store"),
        "unexpected error: {err}"
    );
    let stats_after_fail = store.object_stats();
    assert_eq!(
        stats_after_fail.total_live_objects(),
        stats_before_fail.total_live_objects(),
        "failed instantiation must roll back all partial local handles"
    );
    assert_eq!(store.table_elements_used(), 25_632);

    // Dropping inst1 must automatically reclaim its 12,816 elements on the next Instance::new
    // even without calling store.reclaim() manually!
    drop(inst1);
    let inst3 = Instance::new(&mut store, &module, &imp)
        .expect("automatic reclamation on Instance::new must free inst1's table budget");
    assert_eq!(store.table_elements_used(), 25_632);
    assert_eq!(store.object_stats().live_instances, 2);

    // Dynamically raise budget via Store::set_max_table_elements and verify 4 instances fit!
    store.set_max_table_elements(55_000);
    assert_eq!(store.max_table_elements(), 55_000);
    let inst4 = Instance::new(&mut store, &module, &imp).unwrap();
    let inst5 = Instance::new(&mut store, &module, &imp).unwrap();
    assert_eq!(store.table_elements_used(), 51_264);
    assert!(Instance::new(&mut store, &module, &imp).is_err());

    drop((inst2, inst3, inst4, inst5));
    store.reclaim();
    assert_eq!(store.object_stats().total_live_objects(), 0);
    assert_eq!(store.table_elements_used(), 0);
}

#[test]
fn fifty_thousand_transient_sandboxes_in_one_store_plateau_at_o1_slots_and_budget() {
    let mut store = Store::default();
    // Impose a tight 512-element budget so even a 6-instance table leak would fail immediately!
    store.set_max_table_elements(512);

    // Bounded 2-page Dynamic memory so 50,000 cycles exercise fast mmap/munmap & slot recycling.
    let tag_decl = if cfg!(any(feature = "cranelift", feature = "llvm")) {
        "(tag $t0 (param i32))"
    } else {
        ""
    };
    let wat = format!(
        r#"
        (module
            (import "host" "tick" (func $tick (param i32) (result i32)))
            (memory (export "memory") 1 2)
            (table (export "tbl") 64 256 funcref)
            (global $g0 (mut i32) (i32.const 1))
            (global $g1 (mut i64) (i64.const 2))
            (global $g2 (mut i32) (i32.const 3))
            (global $g3 (mut i64) (i64.const 4))
            (global $g_exp (export "g_exp") (mut i32) (i32.const 10))
            {tag_decl}
            (data (i32.const 0) "\07\00\00\00")
            (func $f_table (param i32) (result i32)
                (i32.add (local.get 0) (global.get $g_exp)))
            (elem (i32.const 0) $f_table)
            (func (export "step") (param i32) (result i32)
                (drop (table.grow 0 (ref.null func) (i32.const 32)))
                (global.set $g0 (i32.add (global.get $g0) (local.get 0)))
                (global.set $g_exp (call $tick (global.get $g0)))
                (i32.add
                    (i32.load (i32.const 0))
                    (call_indirect (param i32) (result i32) (local.get 0) (i32.const 0))))
            (func (export "aux") (result i32)
                (global.get $g2))
        )
    "#
    );

    let module = Module::new(&store, &wat).expect("compile transient sandbox");

    let env = FunctionEnv::new(&mut store, 0u64);
    let persistent_host_fn = Function::new_typed_with_env(
        &mut store,
        &env,
        |mut fenv: FunctionEnvMut<u64>, x: i32| -> i32 {
            *fenv.data_mut() += 1;
            x + 5
        },
    );
    let base_imports = imports! {
        "host" => {
            "tick" => persistent_host_fn.clone(),
        }
    };

    for iter in 0..50_000i32 {
        let inst = Instance::new(&mut store, &module, &base_imports)
            .unwrap_or_else(|e| panic!("failed at transient cycle #{iter}: {e}"));
        let step = inst
            .exports
            .get_typed_function::<i32, i32>(&store, "step")
            .unwrap();
        let out = step.call(&mut store, iter & 0xff).unwrap();
        let expected_g0 = 1 + (iter & 0xff);
        let expected_g_exp = expected_g0 + 5;
        let expected = 7 + ((iter & 0xff) + expected_g_exp);
        assert_eq!(out, expected);

        // Every 500th cycle also create & drop transient host FunctionEnv, Function, Table, and ExternRef.
        if iter % 500 == 0 {
            let tmp_env = FunctionEnv::new(&mut store, vec![iter as u8; 128]);
            let _tmp_fn =
                Function::new_typed_with_env(&mut store, &tmp_env, |_e: FunctionEnvMut<Vec<u8>>| {
                    1i32
                });
            let _tmp_tbl = Table::new(
                &mut store,
                TableType::new(Type::FuncRef, 16, Some(32)),
                Value::FuncRef(None),
            )
            .unwrap();
            let _tmp_ext = ExternRef::new(&mut store, format!("payload-{iter}"));
        }
    }

    assert_eq!(*env.as_ref(&mut store), 50_000);

    // Reclaim after the 50,000th sandbox dropped.
    store.reclaim();
    let stats = store.object_stats();

    // Only `env` and `persistent_host_fn` remain live!
    assert_eq!(stats.live_instances, 0);
    assert_eq!(stats.live_memories, 0);
    assert_eq!(stats.live_tables, 0);
    assert_eq!(stats.live_globals, 0);
    assert_eq!(stats.live_tags, 0);
    assert_eq!(stats.live_extern_objs, 0);
    assert_eq!(stats.live_functions, 1);
    assert_eq!(stats.live_function_environments, 1);
    assert_eq!(store.table_elements_used(), 0);

    // Capacity across 50,000 cycles must plateau at O(1) (1 sandbox + 1 transient extra on iter % 500)!
    assert_eq!(
        stats.capacity_instances, 1,
        "50,000 sequential instances must recycle a single VMInstance slot (found {})",
        stats.capacity_instances
    );
    assert_eq!(stats.capacity_memories, 1);
    assert!(stats.capacity_tables <= 2, "tables cap={}", stats.capacity_tables);
    assert!(stats.capacity_globals <= 8, "globals cap={}", stats.capacity_globals);
    assert!(stats.capacity_functions <= 6, "functions cap={}", stats.capacity_functions);
    assert!(
        stats.capacity_function_environments <= 3,
        "fenvs cap={}",
        stats.capacity_function_environments
    );
}

#[test]
fn surviving_exports_cross_instance_imports_and_escaped_funcrefs_prevent_uaf() {
    let mut store = Store::default();

    // --- Part A: Surviving exported Memory, Global, Table, and Function after dropping Instance ---
    let wat_a = r#"
        (module
            (memory (export "mem") 1 1)
            (table (export "tbl") 4 8 funcref)
            (global $g (export "g") (mut i32) (i32.const 77))
            (data (i32.const 0) "\2a\00\00\00")
            (func (export "read_and_bump") (result i32)
                (global.set $g (i32.add (global.get $g) (i32.const 1)))
                (i32.add (i32.load (i32.const 0)) (global.get $g)))
        )
    "#;
    let mod_a = Module::new(&store, wat_a).unwrap();
    let (mem_a, glob_a, tbl_a, fn_a): (wasmer_engine::Memory, Global, Table, Function) = {
        let inst_a = Instance::new(&mut store, &mod_a, &imports! {}).unwrap();
        let m = inst_a.exports.get_memory("mem").unwrap().clone();
        let g = inst_a.exports.get_global("g").unwrap().clone();
        let t = inst_a.exports.get_table("tbl").unwrap().clone();
        let f = inst_a.exports.get_function("read_and_bump").unwrap().clone();
        (m, g, t, f)
    }; // `inst_a` and `inst_a.exports` dropped here!

    store.reclaim();
    assert_eq!(
        store.object_stats().live_instances,
        1,
        "VMInstance must remain pinned while exported handles survive"
    );
    assert_eq!(mem_a.view(&store).read_u8(0).unwrap(), 42);
    assert_eq!(glob_a.get(&mut store), Value::I32(77));
    assert_eq!(tbl_a.size(&store), 4);
    assert_eq!(
        fn_a.call(&mut store, &[]).unwrap(),
        vec![Value::I32(42 + 78)].into()
    );

    // Drop mem_a, glob_a, tbl_a while keeping ONLY fn_a: fn_a accesses both memory and global!
    drop((mem_a, glob_a, tbl_a));
    store.reclaim();
    assert_eq!(store.object_stats().live_instances, 1);
    assert_eq!(
        fn_a.call(&mut store, &[]).unwrap(),
        vec![Value::I32(42 + 79)].into()
    );

    // Now drop fn_a: entire unit U(inst_a) must reclaim cleanly!
    drop(fn_a);
    store.reclaim();
    assert_eq!(store.object_stats().total_live_objects(), 0);
    assert_eq!(store.table_elements_used(), 0);

    // --- Part B: Shared funcref table (`dlopen` side module dropped while main table points to it) ---
    let main_wat = r#"
        (module
            (type $u (func (param i32) (result i32)))
            (table (export "shared_tbl") 8 16 funcref)
            (func (export "call_slot") (param i32 i32) (result i32)
                (call_indirect (type $u) (local.get 1) (local.get 0)))
        )
    "#;
    let side_wat = r#"
        (module
            (import "env" "shared_tbl" (table $t 8 16 funcref))
            (global $k (mut i32) (i32.const 900))
            (func $side_compute (param i32) (result i32)
                (i32.add (local.get 0) (global.get $k)))
            (elem (table $t) (i32.const 3) func $side_compute)
        )
    "#;
    let main_mod = Module::new(&store, main_wat).unwrap();
    let side_mod = Module::new(&store, side_wat).unwrap();

    let main_inst = Instance::new(&mut store, &main_mod, &imports! {}).unwrap();
    let shared_tbl = main_inst.exports.get_table("shared_tbl").unwrap().clone();
    let table_snap_before_side = shared_tbl
        .snapshot_function_table(&store, &[&main_inst])
        .unwrap();

    {
        let side_imports = imports! {
            "env" => {
                "shared_tbl" => shared_tbl.clone(),
            }
        };
        let _side_inst = Instance::new(&mut store, &side_mod, &side_imports).unwrap();
    } // `_side_inst` dropped while `shared_tbl[3]` still points to `_side_inst`'s `$side_compute`!

    store.reclaim();
    assert_eq!(
        store.object_stats().live_instances,
        2,
        "side VMInstance must be deferred while shared_tbl[3] still holds its VMFuncRef"
    );

    // Calling slot 3 from main_inst MUST succeed with zero UAF!
    let call_slot = main_inst
        .exports
        .get_typed_function::<(i32, i32), i32>(&store, "call_slot")
        .unwrap();
    assert_eq!(call_slot.call(&mut store, 3, 11).unwrap(), 911);

    // Rewinding shared_tbl via CHK-03 `restore_function_table` clears slot 3 -> side_inst reclaims!
    shared_tbl
        .restore_function_table(&mut store, &[&main_inst], &table_snap_before_side)
        .unwrap();
    store.reclaim();
    assert_eq!(
        store.object_stats().live_instances,
        1,
        "once shared_tbl clears side_inst's FuncRef, side_inst must reclaim immediately"
    );

    // --- Part C: Standalone host Function placed in Table, dropped, called, and extracted ---
    let drop_counter = Arc::new(AtomicUsize::new(0));
    struct DropProbe(Arc<AtomicUsize>, i32);
    impl Drop for DropProbe {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    {
        let probe_env = FunctionEnv::new(&mut store, DropProbe(Arc::clone(&drop_counter), 500));
        let host_f = Function::new_typed_with_env(
            &mut store,
            &probe_env,
            |env: FunctionEnvMut<DropProbe>, x: i32| -> i32 { env.data().1 + x },
        );
        shared_tbl
            .set(&mut store, 5, Value::FuncRef(Some(host_f)))
            .unwrap();
    } // `host_f` and `probe_env` dropped on host while `shared_tbl[5]` still points to `host_f`!

    store.reclaim();
    assert_eq!(
        drop_counter.load(Ordering::SeqCst),
        0,
        "host FunctionEnv must stay alive while shared_tbl[5] holds host_f's VMFuncRef"
    );
    assert_eq!(call_slot.call(&mut store, 5, 23).unwrap(), 523);

    // Extract `Function` back out via `Table::get`, then clear `shared_tbl[5]` and drop `main_inst`!
    let extracted_fn = match shared_tbl.get(&mut store, 5).unwrap() {
        Value::FuncRef(Some(f)) => f,
        other => panic!("expected FuncRef, got {other:?}"),
    };
    drop((call_slot, shared_tbl, main_inst));
    store.reclaim();
    assert_eq!(
        drop_counter.load(Ordering::SeqCst),
        0,
        "extracted Function from Table::get must keep underlying host Function & FunctionEnv alive"
    );
    assert_eq!(
        extracted_fn.call(&mut store, &[Value::I32(99)]).unwrap(),
        vec![Value::I32(599)].into()
    );

    drop(extracted_fn);
    store.reclaim();
    assert_eq!(
        drop_counter.load(Ordering::SeqCst),
        1,
        "dropping last extracted Function must drop host Function and FunctionEnv"
    );
    assert_eq!(store.object_stats().total_live_objects(), 0);
}

#[test]
fn reentrant_host_callback_defers_reclamation_until_wasm_call_exits() {
    let mut store = Store::default();

    let victim_mod = Module::new(
        &store,
        r#"(module (table 32 funcref) (func (export "noop")))"#,
    )
    .unwrap();
    let victim_inst = Instance::new(&mut store, &victim_mod, &imports! {}).unwrap();

    struct Holder {
        victim: Option<Instance>,
        mid_call_reclaimed: usize,
        mid_call_live_instances: usize,
    }

    let env = FunctionEnv::new(
        &mut store,
        Holder {
            victim: Some(victim_inst),
            mid_call_reclaimed: usize::MAX,
            mid_call_live_instances: 0,
        },
    );
    let drop_in_callback = Function::new_typed_with_env(&mut store, &env, |mut fenv: FunctionEnvMut<Holder>| {
        // Drop `victim` while a Wasm frame is active on this Store!
        fenv.data_mut().victim = None;
        let reclaimed_now = fenv.as_store_mut().reclaim();
        let live_now = fenv.as_store_ref().object_stats().live_instances;
        fenv.data_mut().mid_call_reclaimed = reclaimed_now;
        fenv.data_mut().mid_call_live_instances = live_now;
    });

    let caller_mod = Module::new(
        &store,
        r#"
        (module
            (import "env" "cb" (func $cb))
            (func (export "go") (call $cb))
        )
        "#,
    )
    .unwrap();
    let caller_inst = Instance::new(
        &mut store,
        &caller_mod,
        &imports! { "env" => { "cb" => drop_in_callback.clone() } },
    )
    .unwrap();

    caller_inst
        .exports
        .get_typed_function::<(), ()>(&store, "go")
        .unwrap()
        .call(&mut store)
        .unwrap();

    {
        let h = env.as_ref(&mut store);
        assert_eq!(
            h.mid_call_reclaimed, 0,
            "reclaim_unused must defer freeing slots while active Wasm frames exist on the Store"
        );
        assert_eq!(h.mid_call_live_instances, 2);
    }

    // Now that `go` has exited (`has_active_entries() == false`), `store.reclaim()` frees `victim`!
    let reclaimed_after = store.reclaim();
    assert!(reclaimed_after >= 2);
    assert_eq!(store.object_stats().live_instances, 1);

    drop((caller_inst, drop_in_callback, env));
    store.reclaim();
    assert_eq!(store.object_stats().total_live_objects(), 0);
}

#[test]
fn wasix_host_imported_indirect_function_table_and_side_module_component_reclaims_completely() {
    let mut store = Store::default();

    let main_mod = Module::new(
        &store,
        r#"
        (module
            (type $u (func (param i32) (result i32)))
            (import "env" "__indirect_function_table" (table $t 64 128 funcref))
            (func $main_helper (export "main_helper") (param i32) (result i32)
                (i32.add (local.get 0) (i32.const 10)))
            (elem (table $t) (i32.const 1) func $main_helper)
            (func (export "dispatch") (param i32 i32) (result i32)
                (call_indirect (type $u) (local.get 1) (local.get 0)))
        )
        "#,
    )
    .unwrap();

    let side_mod = Module::new(
        &store,
        r#"
        (module
            (import "env" "__indirect_function_table" (table $t 64 128 funcref))
            (import "env" "main_helper" (func $main_helper (param i32) (result i32)))
            (func $side_fn (param i32) (result i32)
                (i32.mul (call $main_helper (local.get 0)) (i32.const 3)))
            (elem (table $t) (i32.const 2) func $side_fn)
        )
        "#,
    )
    .unwrap();

    // Test staged arbitrary drop order: drop `host_tbl` and `main_inst` FIRST (while `side_inst`
    // remains alive), verify `main_inst` stays pinned until `side_inst` ALSO drops, then verify
    // the entire connected component (`main_inst`, `side_inst`, `host_tbl`) reclaims to 0!
    let side_survivor = {
        let host_tbl = Table::new(
            &mut store,
            TableType::new(Type::FuncRef, 64, Some(128)),
            Value::FuncRef(None),
        )
        .unwrap();
        let main_inst = Instance::new(
            &mut store,
            &main_mod,
            &imports! { "env" => { "__indirect_function_table" => host_tbl.clone() } },
        )
        .unwrap();
        let main_helper = main_inst.exports.get_function("main_helper").unwrap().clone();
        let side_inst = Instance::new(
            &mut store,
            &side_mod,
            &imports! {
                "env" => {
                    "__indirect_function_table" => host_tbl.clone(),
                    "main_helper" => main_helper,
                }
            },
        )
        .unwrap();
        let dispatch = main_inst
            .exports
            .get_typed_function::<(i32, i32), i32>(&store, "dispatch")
            .unwrap();
        assert_eq!(dispatch.call(&mut store, 2, 5).unwrap(), (5 + 10) * 3);
        side_inst
    }; // `host_tbl`, `main_inst`, and `dispatch` dropped here!

    store.reclaim();
    assert_eq!(
        store.object_stats().live_instances,
        2,
        "main_inst must remain alive while side_survivor imports main_helper"
    );

    drop(side_survivor);
    store.reclaim();
    let final_stats = store.object_stats();
    assert_eq!(final_stats.total_live_objects(), 0);
    assert_eq!(store.table_elements_used(), 0);
}
