//! Multi-instance dynamic-linking (`dlopen`) checkpointing, post-snapshot `dlopen` unwind,
//! cross-`Store` group fork, and all-or-nothing atomicity tests for `CHK-04` (`InstanceGroupSnapshot`).

#![cfg(all(feature = "sys", feature = "cranelift"))]

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use wasmer_compiler::{BaseTunables, Tunables};
use wasmer_compiler_cranelift::Cranelift;
use wasmer_engine::sys::{NativeEngineExt, Target};
use wasmer_engine::{
    Engine, ExternRef, Function, FunctionEnv, FunctionEnvMut, Global, Instance,
    InstanceGroupSnapshot, Memory, MemoryType, Module, Store, Table, TableType, Type, Value,
    imports,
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

fn main_executable_wasm() -> Vec<u8> {
    wat::parse_str(
        r#"
        (module
          (type $unary (func (param i32) (result i32)))
          (import "env" "memory" (memory 2 8))
          (import "env" "__indirect_function_table" (table 4 funcref))
          (import "env" "__stack_pointer" (global $sp (mut i32)))
          (import "env" "host_scale" (func $host_scale (type $unary)))

          (global $tls_base (export "__tls_base") (mut i32) (i32.const 0))
          ;; Non-exported internal allocator/state global (like mimalloc TLS cursor)
          (global $internal_cursor (mut i32) (i32.const 100))

          (func $main_cb (type $unary) (param $x i32) (result i32)
            (global.set $internal_cursor (i32.add (global.get $internal_cursor) (i32.const 3)))
            (i32.add (call $host_scale (local.get $x))
                     (i32.add (global.get $internal_cursor) (global.get $tls_base))))

          (func (export "read_internal_cursor") (result i32)
            (global.get $internal_cursor))

          (func (export "run_pipeline") (param $x i32) (param $ml_slot i32) (result i32)
            (global.set $sp (i32.sub (global.get $sp) (i32.const 16)))
            (local.set $x (call_indirect (type $unary) (local.get $x) (local.get $ml_slot)))
            (global.set $sp (i32.add (global.get $sp) (i32.const 16)))
            (local.get $x))

          (elem (i32.const 0) func $main_cb $host_scale)
        )
        "#,
    )
    .expect("parse main executable WAT")
}

fn libmath_side1_wasm() -> Vec<u8> {
    wat::parse_str(
        r#"
        (module
          (type $unary (func (param i32) (result i32)))
          (import "env" "memory" (memory 2 8))
          (import "env" "__indirect_function_table" (table 4 funcref))
          (import "env" "__stack_pointer" (global $sp (mut i32)))
          (import "env" "__memory_base" (global $mbase i32))
          (import "env" "__table_base" (global $tbase i32))
          (import "GOT.mem" "shared_coeff" (global $got_coeff (mut i32)))
          (import "GOT.func" "main_cb_slot" (global $got_main_cb (mut i32)))

          (global $tls_base (export "__tls_base") (mut i32) (i32.const 0))
          ;; Non-exported internal mutable i64 invocation counter
          (global $math_calls (mut i64) (i64.const 10))

          (func (export "__wasm_apply_data_relocs")
            (i32.store (global.get $mbase) (i32.load (global.get $got_coeff))))

          (func (export "read_math_calls") (result i64)
            (global.get $math_calls))

          (func $math_transform (type $unary) (param $x i32) (result i32)
            (local $coeff i32)
            (global.set $math_calls (i64.add (global.get $math_calls) (i64.const 1)))
            (local.set $coeff (i32.load (global.get $mbase)))
            (call_indirect (type $unary)
              (i32.add (i32.mul (local.get $x) (local.get $coeff))
                       (i32.add (i32.wrap_i64 (global.get $math_calls)) (global.get $tls_base)))
              (global.get $got_main_cb)))

          (func $math_helper_extra (type $unary) (param $x i32) (result i32)
            (i32.add (local.get $x) (i32.const 1)))

          (elem (global.get $tbase) func $math_transform $math_helper_extra)
        )
        "#,
    )
    .expect("parse libmath_side1 WAT")
}

fn libml_side2_wasm() -> Vec<u8> {
    wat::parse_str(
        r#"
        (module
          (type $unary (func (param i32) (result i32)))
          (import "env" "memory" (memory 2 8))
          (import "env" "__indirect_function_table" (table 4 funcref))
          (import "env" "__stack_pointer" (global $sp (mut i32)))
          (import "env" "__memory_base" (global $mbase i32))
          (import "env" "__table_base" (global $tbase i32))
          (import "GOT.mem" "ml_bias_addr" (global $got_bias (mut i32)))
          (import "GOT.func" "math_slot" (global $got_math_slot (mut i32)))

          (global $tls_base (export "__tls_base") (mut i32) (i32.const 0))
          ;; Non-exported internal mutable i32 accumulator
          (global $ml_step (mut i32) (i32.const 5))

          (func (export "__wasm_apply_data_relocs")
            (i32.store (global.get $mbase) (i32.add (i32.load (global.get $got_bias)) (i32.const 9))))

          (func (export "read_ml_step") (result i32)
            (global.get $ml_step))

          (func $ml_score (type $unary) (param $x i32) (result i32)
            (local $m i32)
            (global.set $ml_step (i32.add (global.get $ml_step) (i32.const 2)))
            (local.set $m (call_indirect (type $unary) (local.get $x) (global.get $got_math_slot)))
            (i32.add (local.get $m)
                     (i32.add (i32.load (global.get $mbase))
                              (i32.add (global.get $ml_step) (global.get $tls_base)))))

          ;; Extra functions so `libml_side2` has a distinct total function count from `libmath_side1`!
          (func $ml_aux1 (result i32) (i32.const 11))
          (func $ml_aux2 (result i32) (i32.const 22))

          (elem (global.get $tbase) func $ml_score)
        )
        "#,
    )
    .expect("parse libml_side2 WAT")
}

fn libextra_side3_wasm() -> Vec<u8> {
    wat::parse_str(
        r#"
        (module
          (type $unary (func (param i32) (result i32)))
          (import "env" "memory" (memory 2 8))
          (import "env" "__indirect_function_table" (table 4 funcref))
          (import "env" "__table_base" (global $tbase i32))

          (global $extra_state (mut i32) (i32.const 9000))

          (func $extra_override (type $unary) (param $x i32) (result i32)
            (global.set $extra_state (i32.add (global.get $extra_state) (i32.const 100)))
            (i32.sub (global.get $extra_state) (local.get $x)))

          (elem (global.get $tbase) func $extra_override)
        )
        "#,
    )
    .expect("parse libextra_side3 WAT")
}

#[allow(clippy::type_complexity)]
fn build_three_module_world(
    engine: &Engine,
    main_mod: &Module,
    side1_mod: &Module,
    side2_mod: &Module,
    initial_extra_table_pad: u32,
) -> (
    Store,
    Memory,
    Table,
    Vec<Instance>,
    Global,
    Arc<AtomicUsize>,
) {
    let mut store = Store::new(engine.clone());
    let hits = Arc::new(AtomicUsize::new(0));
    let env = FunctionEnv::new(&mut store, hits.clone());
    let host_scale = Function::new_typed_with_env(
        &mut store,
        &env,
        |fe: FunctionEnvMut<Arc<AtomicUsize>>, x: i32| -> i32 {
            fe.data().fetch_add(1, Ordering::SeqCst);
            x * 2
        },
    );

    let mem = Memory::new(&mut store, MemoryType::new(2, Some(8), false).unwrap()).unwrap();
    let tbl = Table::new(
        &mut store,
        TableType::new(Type::FuncRef, 4, None),
        Value::FuncRef(None),
    )
    .unwrap();
    let sp = Global::new_mut(&mut store, Value::I32(65536)).unwrap();

    // Seed shared data words at 0x100 (coeff = 5) and 0x104 (ml_bias = 17)
    mem.view(&store)
        .write(0x100, &5i32.to_le_bytes())
        .unwrap();
    mem.view(&store)
        .write(0x104, &17i32.to_le_bytes())
        .unwrap();

    let main_inst = Instance::new(
        &mut store,
        main_mod,
        &imports! {
            "env" => {
                "memory" => mem.clone(),
                "__indirect_function_table" => tbl.clone(),
                "__stack_pointer" => sp.clone(),
                "host_scale" => host_scale,
            }
        },
    )
    .unwrap();
    main_inst
        .exports
        .get_global("__tls_base")
        .unwrap()
        .set(&mut store, Value::I32(0x200))
        .unwrap();

    // Load `libmath_side1.so`: grow table 4 -> 7 (`tbase = 4`)
    tbl.grow(&mut store, 3, Value::FuncRef(None)).unwrap();
    let got_coeff = Global::new_mut(&mut store, Value::I32(0x100)).unwrap();
    let got_main_cb = Global::new_mut(&mut store, Value::I32(0)).unwrap();
    let mbase1 = Global::new(&mut store, Value::I32(0x1000)).unwrap();
    let tbase1 = Global::new(&mut store, Value::I32(4)).unwrap();
    let side1_inst = Instance::new(
        &mut store,
        side1_mod,
        &imports! {
            "env" => {
                "memory" => mem.clone(),
                "__indirect_function_table" => tbl.clone(),
                "__stack_pointer" => sp.clone(),
                "__memory_base" => mbase1,
                "__table_base" => tbase1,
            },
            "GOT.mem" => { "shared_coeff" => got_coeff },
            "GOT.func" => { "main_cb_slot" => got_main_cb },
        },
    )
    .unwrap();
    side1_inst
        .exports
        .get_global("__tls_base")
        .unwrap()
        .set(&mut store, Value::I32(0x300))
        .unwrap();
    side1_inst
        .exports
        .get_typed_function::<(), ()>(&store, "__wasm_apply_data_relocs")
        .unwrap()
        .call(&mut store)
        .unwrap();

    // Load `libml_side2.so`: grow table 7 -> 8 + initial_extra_table_pad (`tbase = 7`)
    tbl.grow(&mut store, 1 + initial_extra_table_pad, Value::FuncRef(None))
        .unwrap();
    let got_bias = Global::new_mut(&mut store, Value::I32(0x104)).unwrap();
    let got_math_slot = Global::new_mut(&mut store, Value::I32(4)).unwrap();
    let mbase2 = Global::new(&mut store, Value::I32(0x2000)).unwrap();
    let tbase2 = Global::new(&mut store, Value::I32(7)).unwrap();
    let side2_inst = Instance::new(
        &mut store,
        side2_mod,
        &imports! {
            "env" => {
                "memory" => mem.clone(),
                "__indirect_function_table" => tbl.clone(),
                "__stack_pointer" => sp,
                "__memory_base" => mbase2,
                "__table_base" => tbase2,
            },
            "GOT.mem" => { "ml_bias_addr" => got_bias },
            "GOT.func" => { "math_slot" => got_math_slot.clone() },
        },
    )
    .unwrap();
    side2_inst
        .exports
        .get_global("__tls_base")
        .unwrap()
        .set(&mut store, Value::I32(0x400))
        .unwrap();
    side2_inst
        .exports
        .get_typed_function::<(), ()>(&store, "__wasm_apply_data_relocs")
        .unwrap()
        .call(&mut store)
        .unwrap();

    (
        store,
        mem,
        tbl,
        vec![main_inst, side1_inst, side2_inst],
        got_math_slot,
        hits,
    )
}

#[test]
fn chk04_three_module_group_checkpoint_post_snapshot_dlopen_unwind_and_cross_store_fork() {
    let engine = make_engine();
    let main_mod = Module::new(&engine, main_executable_wasm()).unwrap();
    let side1_mod = Module::new(&engine, libmath_side1_wasm()).unwrap();
    let side2_mod = Module::new(&engine, libml_side2_wasm()).unwrap();
    let side3_mod = Module::new(&engine, libextra_side3_wasm()).unwrap();

    let (mut store_a, mem_a, tbl_a, mut loaded_a, got_math_slot_a, hits_a) =
        build_three_module_world(&engine, &main_mod, &side1_mod, &side2_mod, 2);
    assert_eq!(tbl_a.size(&store_a), 10);

    let run_a = loaded_a[0]
        .exports
        .get_typed_function::<(i32, i32), i32>(&store_a, "run_pipeline")
        .unwrap();

    // Advance 2 live multi-module turns before capturing Checkpoint C (`[main, side1, side2]`)
    let _t1 = run_a.call(&mut store_a, 7, 7).unwrap();
    let _t2 = run_a.call(&mut store_a, 11, 7).unwrap();
    assert_eq!(hits_a.load(Ordering::SeqCst), 2);

    let mut mem_snap = vec![0u8; 2 * 65536];
    mem_a.view(&store_a).read(0, &mut mem_snap).unwrap();

    let refs_c: Vec<&Instance> = loaded_a.iter().collect();
    let group_snap = InstanceGroupSnapshot::capture(&store_a, &refs_c, &[&tbl_a])
        .expect("CHK-04 capture 3-instance group");
    assert_eq!(group_snap.instance_count(), 3);
    assert_eq!(group_snap.table_count(), 1);
    assert_eq!(group_snap.tables()[0].table_size(), 10);

    // Post-snapshot speculative execution: `dlopen("libextra_side3.so")` grows table 10 -> 15,
    // patches `GOT.func.math_slot` to point at `side3`'s slot 10, and mutates all modules!
    tbl_a.grow(&mut store_a, 5, Value::FuncRef(None)).unwrap();
    assert_eq!(tbl_a.size(&store_a), 15);
    let tbase3_a = Global::new(&mut store_a, Value::I32(10)).unwrap();
    let side3_a = Instance::new(
        &mut store_a,
        &side3_mod,
        &imports! {
            "env" => {
                "memory" => mem_a.clone(),
                "__indirect_function_table" => tbl_a.clone(),
                "__table_base" => tbase3_a,
            }
        },
    )
    .unwrap();
    loaded_a.push(side3_a);
    assert_eq!(loaded_a.len(), 4);

    // Redirect `libml_side2`'s `GOT.func.math_slot` from slot 4 (`side1`) -> slot 10 (`side3`)!
    got_math_slot_a.set(&mut store_a, Value::I32(10)).unwrap();
    let hooked_out = run_a.call(&mut store_a, 13, 7).unwrap();

    // 1) Rewind & unwind post-snapshot `dlopen`ed `libextra_side3.so` atomically!
    mem_a.view(&store_a).write(0, &mem_snap).unwrap();
    let unwound = group_snap
        .restore_and_unwind_extra(&mut store_a, &mut loaded_a, &[&tbl_a])
        .expect("CHK-04 restore_and_unwind_extra");
    assert_eq!(unwound, 1, "post-snapshot side3 must be unwound");
    assert_eq!(loaded_a.len(), 3);
    assert_eq!(
        tbl_a.size(&store_a),
        10,
        "shared table must shrink from 15 back to 10"
    );
    assert_eq!(
        got_math_slot_a.get(&mut store_a),
        Value::I32(4),
        "GOT.func.math_slot must be restored back to side1 slot 4"
    );

    let expected_turn3 = run_a.call(&mut store_a, 13, 7).unwrap();
    assert_ne!(
        expected_turn3, hooked_out,
        "rewound pipeline must no longer execute unwound side3 override"
    );
    let expected_cursor = loaded_a[0]
        .exports
        .get_typed_function::<(), i32>(&store_a, "read_internal_cursor")
        .unwrap()
        .call(&mut store_a)
        .unwrap();
    let expected_math_calls = loaded_a[1]
        .exports
        .get_typed_function::<(), i64>(&store_a, "read_math_calls")
        .unwrap()
        .call(&mut store_a)
        .unwrap();
    let expected_ml_step = loaded_a[2]
        .exports
        .get_typed_function::<(), i32>(&store_a, "read_ml_step")
        .unwrap()
        .call(&mut store_a)
        .unwrap();

    // 2) Cross-Store / Cross-Thread Fork using a snapshot whose source Store was completely DROPPED!
    let dropped_store_group_snap = {
        let (mut ep_store, ep_mem, ep_tbl, ep_loaded, _, _) =
            build_three_module_world(&engine, &main_mod, &side1_mod, &side2_mod, 2);
        let ep_run = ep_loaded[0]
            .exports
            .get_typed_function::<(i32, i32), i32>(&ep_store, "run_pipeline")
            .unwrap();
        let _ = ep_run.call(&mut ep_store, 7, 7).unwrap();
        let _ = ep_run.call(&mut ep_store, 11, 7).unwrap();
        let _ = ep_mem;
        let ep_refs: Vec<&Instance> = ep_loaded.iter().collect();
        InstanceGroupSnapshot::capture(&ep_store, &ep_refs, &[&ep_tbl]).unwrap()
    };
    assert_eq!(dropped_store_group_snap, group_snap);

    let hits_a_before_fork = hits_a.load(Ordering::SeqCst);
    let eng_b = engine.clone();
    let m0 = main_mod.clone();
    let m1 = side1_mod.clone();
    let m2 = side2_mod.clone();
    let (fork_turn3, fork_cursor, fork_math_calls, fork_ml_step, fork_hits_b) =
        std::thread::spawn(move || {
            // Note `initial_extra_table_pad = 0` so `tbl_b` starts at size 8 and `restore` grows 8 -> 10!
            let (mut store_b, mem_b, tbl_b, loaded_b, got_math_b, hits_b) =
                build_three_module_world(&eng_b, &m0, &m1, &m2, 0);
            assert_eq!(tbl_b.size(&store_b), 8);
            // Scramble `got_math_b` and `__tls_base` before restoring to prove `restore` overwrites all of them!
            got_math_b.set(&mut store_b, Value::I32(99)).unwrap();
            loaded_b[2]
                .exports
                .get_global("__tls_base")
                .unwrap()
                .set(&mut store_b, Value::I32(0x7777))
                .unwrap();

            mem_b.view(&store_b).write(0, &mem_snap).unwrap();
            let refs_b: Vec<&Instance> = loaded_b.iter().collect();
            dropped_store_group_snap
                .restore(&mut store_b, &refs_b, &[&tbl_b])
                .expect("cross-Store 3-instance group restore");
            assert_eq!(tbl_b.size(&store_b), 10);
            assert_eq!(got_math_b.get(&mut store_b), Value::I32(4));

            let run_b = loaded_b[0]
                .exports
                .get_typed_function::<(i32, i32), i32>(&store_b, "run_pipeline")
                .unwrap();
            let t3 = run_b.call(&mut store_b, 13, 7).unwrap();
            let cur = loaded_b[0]
                .exports
                .get_typed_function::<(), i32>(&store_b, "read_internal_cursor")
                .unwrap()
                .call(&mut store_b)
                .unwrap();
            let mcalls = loaded_b[1]
                .exports
                .get_typed_function::<(), i64>(&store_b, "read_math_calls")
                .unwrap()
                .call(&mut store_b)
                .unwrap();
            let mstep = loaded_b[2]
                .exports
                .get_typed_function::<(), i32>(&store_b, "read_ml_step")
                .unwrap()
                .call(&mut store_b)
                .unwrap();
            (t3, cur, mcalls, mstep, hits_b.load(Ordering::SeqCst))
        })
        .join()
        .unwrap();

    assert_eq!(fork_turn3, expected_turn3);
    assert_eq!(fork_cursor, expected_cursor);
    assert_eq!(fork_math_calls, expected_math_calls);
    assert_eq!(fork_ml_step, expected_ml_step);
    assert_eq!(fork_hits_b, 1);
    assert_eq!(hits_a.load(Ordering::SeqCst), hits_a_before_fork);
}

#[test]
fn chk04_all_or_nothing_atomicity_and_adversarial_validation() {
    let engine = make_engine();
    let main_mod = Module::new(&engine, main_executable_wasm()).unwrap();
    let side1_mod = Module::new(&engine, libmath_side1_wasm()).unwrap();
    let side2_mod = Module::new(&engine, libml_side2_wasm()).unwrap();
    let side3_mod = Module::new(&engine, libextra_side3_wasm()).unwrap();

    let (mut store1, _mem1, tbl1, mut loaded1, _got_math1, _) =
        build_three_module_world(&engine, &main_mod, &side1_mod, &side2_mod, 2);
    let refs1: Vec<&Instance> = loaded1.iter().collect();
    let snap = InstanceGroupSnapshot::capture(&store1, &refs1, &[&tbl1]).unwrap();

    // Advance state so `main` (`internal_cursor`), `side1` (`math_calls`), `side2` (`ml_step`),
    // and `tbl1` (`size = 13`) all differ from `snap` (`size = 10`).
    let run1 = loaded1[0]
        .exports
        .get_typed_function::<(i32, i32), i32>(&store1, "run_pipeline")
        .unwrap();
    let _ = run1.call(&mut store1, 21, 7).unwrap();
    tbl1.grow(&mut store1, 3, Value::FuncRef(None)).unwrap();
    assert_eq!(tbl1.size(&store1), 13);

    let cursor_after = loaded1[0]
        .exports
        .get_typed_function::<(), i32>(&store1, "read_internal_cursor")
        .unwrap()
        .call(&mut store1)
        .unwrap();
    let math_calls_after = loaded1[1]
        .exports
        .get_typed_function::<(), i64>(&store1, "read_math_calls")
        .unwrap()
        .call(&mut store1)
        .unwrap();
    let ml_step_after = loaded1[2]
        .exports
        .get_typed_function::<(), i32>(&store1, "read_ml_step")
        .unwrap()
        .call(&mut store1)
        .unwrap();

    // 1) Swapped side-module order `[&main, &side2, &side1]` (note `side1` and `side2` both have
    //    4 total globals, so only function-count + global-type Pass 1A catches the swap!):
    //    MUST fail AND leave `main` (`ordinal 0`) and `tbl1` 100% untouched!
    let err_swapped = snap
        .restore(
            &mut store1,
            &[&loaded1[0], &loaded1[2], &loaded1[1]],
            &[&tbl1],
        )
        .unwrap_err();
    assert!(
        err_swapped.contains("instance ordinal 1"),
        "unexpected error: {err_swapped}"
    );
    assert_eq!(
        loaded1[0]
            .exports
            .get_typed_function::<(), i32>(&store1, "read_internal_cursor")
            .unwrap()
            .call(&mut store1)
            .unwrap(),
        cursor_after,
        "Pass 1 failure on side module MUST NOT partially mutate main instance globals!"
    );
    assert_eq!(tbl1.size(&store1), 13);

    // 2) Incompatible `side_2` (`side3_inst` substituted at ordinal 2): `main` and `side1` pass,
    //    ordinal 2 fails -> ZERO partial mutation of `main` or `side1`!
    let tbase3_1 = Global::new(&mut store1, Value::I32(10)).unwrap();
    let side3_inst = Instance::new(
        &mut store1,
        &side3_mod,
        &imports! {
            "env" => {
                "memory" => _mem1.clone(),
                "__indirect_function_table" => tbl1.clone(),
                "__table_base" => tbase3_1,
            }
        },
    )
    .unwrap();
    let err_ord2 = snap
        .restore(
            &mut store1,
            &[&loaded1[0], &loaded1[1], &side3_inst],
            &[&tbl1],
        )
        .unwrap_err();
    assert!(
        err_ord2.contains("instance ordinal 2"),
        "unexpected error: {err_ord2}"
    );
    assert_eq!(
        loaded1[0]
            .exports
            .get_typed_function::<(), i32>(&store1, "read_internal_cursor")
            .unwrap()
            .call(&mut store1)
            .unwrap(),
        cursor_after
    );
    assert_eq!(
        loaded1[1]
            .exports
            .get_typed_function::<(), i64>(&store1, "read_math_calls")
            .unwrap()
            .call(&mut store1)
            .unwrap(),
        math_calls_after,
        "Pass 1 failure at ordinal 2 MUST NOT partially mutate ordinal 1 globals!"
    );

    // 3) All 3 Instances valid, but Table fails Pass 1B (`ExternRef` table OR wrong table count):
    //    ZERO partial mutation across ANY of the 3 valid Instances!
    let ext_init = ExternRef::new(&mut store1, 1u32);
    let ext_tbl = Table::new(
        &mut store1,
        TableType::new(Type::ExternRef, 10, None),
        Value::ExternRef(Some(ext_init)),
    )
    .unwrap();
    let refs_valid: Vec<&Instance> = loaded1.iter().collect();
    assert!(snap.restore(&mut store1, &refs_valid, &[&ext_tbl]).is_err());
    assert!(snap.restore(&mut store1, &refs_valid, &[]).is_err());
    assert!(
        snap.restore(&mut store1, &refs_valid, &[&tbl1, &tbl1])
            .is_err()
    );
    assert_eq!(
        loaded1[0]
            .exports
            .get_typed_function::<(), i32>(&store1, "read_internal_cursor")
            .unwrap()
            .call(&mut store1)
            .unwrap(),
        cursor_after,
        "Pass 1B table failure MUST NOT partially mutate valid Instances!"
    );
    assert_eq!(
        loaded1[2]
            .exports
            .get_typed_function::<(), i32>(&store1, "read_ml_step")
            .unwrap()
            .call(&mut store1)
            .unwrap(),
        ml_step_after
    );

    // 4) Store table-element budget overflow in Pass 1B leaves valid Instances 100% untouched!
    {
        let mut capped_engine = Engine::new(
            Box::new(Cranelift::default()),
            Target::default(),
            Features::default(),
        );
        capped_engine.set_tunables(CappedTableTunables {
            base: BaseTunables::new(),
            max_elements: 9, // `snap` needs 10 table elements!
        });
        let (mut c_store, _c_mem, c_tbl, c_loaded, _, _) =
            build_three_module_world(&capped_engine, &main_mod, &side1_mod, &side2_mod, 0);
        // `c_tbl` has 8 elements (`<= 9` cap); restoring `snap` (`10` elements) exceeds cap `9`!
        let c_run = c_loaded[0]
            .exports
            .get_typed_function::<(i32, i32), i32>(&c_store, "run_pipeline")
            .unwrap();
        let _ = c_run.call(&mut c_store, 3, 7).unwrap();
        let c_cursor_before = c_loaded[0]
            .exports
            .get_typed_function::<(), i32>(&c_store, "read_internal_cursor")
            .unwrap()
            .call(&mut c_store)
            .unwrap();
        let c_refs: Vec<&Instance> = c_loaded.iter().collect();
        let err_budget = snap.restore(&mut c_store, &c_refs, &[&c_tbl]).unwrap_err();
        assert!(
            err_budget.contains("exceed the room left in the store"),
            "unexpected error: {err_budget}"
        );
        assert_eq!(
            c_loaded[0]
                .exports
                .get_typed_function::<(), i32>(&c_store, "read_internal_cursor")
                .unwrap()
                .call(&mut c_store)
                .unwrap(),
            c_cursor_before,
            "table-budget rejection in Pass 1B MUST leave all 3 Instance globals unmodified!"
        );
        assert_eq!(c_tbl.size(&c_store), 8);
    }

    // 5) Empty group, duplicate Instance handles, wrong Store, and undersized `restore_and_unwind_extra`.
    assert!(InstanceGroupSnapshot::capture(&store1, &[], &[&tbl1]).is_err());
    assert!(
        InstanceGroupSnapshot::capture(&store1, &[&loaded1[0], &loaded1[0]], &[&tbl1]).is_err()
    );

    let (mut store2, _, tbl2, loaded2, _, _) =
        build_three_module_world(&engine, &main_mod, &side1_mod, &side2_mod, 2);
    assert!(
        snap.restore(
            &mut store1,
            &[&loaded1[0], &loaded1[1], &loaded2[2]],
            &[&tbl1]
        )
        .is_err()
    );
    assert!(snap.restore(&mut store1, &refs_valid, &[&tbl2]).is_err());
    assert!(snap.restore(&mut store2, &refs_valid, &[&tbl2]).is_err());

    let mut short_vec = vec![loaded1[0].clone(), loaded1[1].clone()];
    assert!(
        snap.restore_and_unwind_extra(&mut store1, &mut short_vec, &[&tbl1])
            .is_err()
    );
    assert_eq!(short_vec.len(), 2);

    // Finally confirm a valid restore on `loaded1` STILL succeeds cleanly after all rejected attempts!
    assert_eq!(
        snap.restore_and_unwind_extra(&mut store1, &mut loaded1, &[&tbl1])
            .unwrap(),
        0
    );
    assert_eq!(tbl1.size(&store1), 10);
}
