#![cfg(all(feature = "sys", feature = "wat"))]

use std::sync::{Arc, Barrier};
use std::thread;

use wasmer_engine::sys::{BaseTunables, NativeEngineExt};
use wasmer_engine::{
    CowLinearMemory, Engine, Global, Imports, Instance, InstanceGroupMultiplexer, Memory,
    MemoryStyle, MemoryType, Module, Pages, Store, Table, TableType, Type, Value, WorldExecutor,
    WorldSlot, imports,
};

fn make_dynamic_engine() -> Engine {
    let mut engine = Engine::default();
    let tunables = BaseTunables::new()
        .with_memory_style(MemoryStyle::Dynamic {
            offset_guard_size: 0,
        })
        .with_wasm_stack_size(2 * 1024 * 1024);
    engine.set_tunables(tunables);
    engine
}

fn make_local_cow_engine(reservation_pages: u32) -> Engine {
    let mut engine = Engine::default();
    let tunables = BaseTunables::new()
        .with_memory_style(MemoryStyle::Dynamic {
            offset_guard_size: 0,
        })
        .with_cow_memory(Pages::try_from_pages(reservation_pages).unwrap());
    engine.set_tunables(tunables);
    engine
}

const STANDALONE_WORLD_WAT: &str = r#"
(module
  (memory (export "memory") 2 16)
  (table (export "dispatch") 2 8 funcref)
  ;; Non-exported internal mutable global (e.g. mimalloc / allocator bump cursor)
  (global $internal_cursor (mut i32) (i32.const 4096))
  (global $turn (export "turn") (mut i32) (i32.const 0))
  (type $op_t (func (param i32) (result i32)))

  (func $op_mul (type $op_t) (param $x i32) (result i32)
    (i32.add (i32.mul (local.get $x) (i32.const 17)) (i32.const 3))
  )
  (func $op_xor (type $op_t) (param $x i32) (result i32)
    (i32.xor (local.get $x) (i32.const 0x5a5a5a5a))
  )
  (elem (i32.const 0) $op_mul $op_xor)

  (func (export "seed_world") (param $world_id i32)
    (i32.store (i32.const 0) (local.get $world_id))
    (i32.store (i32.const 65536) (i32.mul (local.get $world_id) (i32.const 131)))
    (global.set $internal_cursor (i32.add (i32.const 4096) (i32.mul (local.get $world_id) (i32.const 8))))
    (global.set $turn (i32.const 1))
  )

  (func (export "step_world") (param $action i32) (result i32)
    (local $cur_id i32)
    (local $acc i32)
    (local $next i32)
    (local $ptr i32)
    (local.set $cur_id (i32.load (i32.const 0)))
    (local.set $acc (i32.load (i32.const 65536)))
    (local.set $next
      (call_indirect (type $op_t)
        (i32.add (local.get $acc) (i32.mul (local.get $action) (i32.const 97)))
        (i32.and (local.get $action) (i32.const 1))
      )
    )
    (i32.store (i32.const 65536) (local.get $next))
    (local.set $ptr (global.get $internal_cursor))
    (i32.store (local.get $ptr) (i32.xor (local.get $cur_id) (local.get $next)))
    (global.set $internal_cursor (i32.add (local.get $ptr) (i32.const 4)))
    (global.set $turn (i32.add (global.get $turn) (i32.const 1)))
    (i32.xor
      (i32.add (local.get $next) (global.get $turn))
      (global.get $internal_cursor)
    )
  )

  (func (export "grow_and_write_tail") (param $delta_pages i32) (param $sentinel i32) (result i32)
    (local $old i32)
    (local.set $old (memory.grow (local.get $delta_pages)))
    (if (i32.lt_s (local.get $old) (i32.const 0))
      (then (return (i32.const -1)))
    )
    (i32.store (i32.mul (local.get $old) (i32.const 65536)) (local.get $sentinel))
    (memory.size)
  )

  (func (export "read_word") (param $byte_offset i32) (result i32)
    (i32.load (local.get $byte_offset))
  )
)
"#;

#[test]
fn multiplex_2048_world_slots_across_4_worker_executors_with_zero_cross_bleed() {
    let engine = make_local_cow_engine(16);
    let boot_store = Store::new(engine.clone());
    let module = Module::new(&boot_store, STANDALONE_WORLD_WAT).unwrap();

    // Boot 1 golden executor, initialize turn 0, and fork 2,048 independent WorldSlots!
    let golden_slot: WorldSlot<u32> = {
        let mut store = Store::new(engine.clone());
        let instance = Instance::new(&mut store, &module, &imports! {}).unwrap();
        let exec = WorldExecutor::from_single_instance(store, instance).unwrap();
        exec.checkpoint_slot(0u32).unwrap()
    };

    let total_worlds = 2048usize;
    let num_workers = 4usize;
    let worlds_per_worker = total_worlds / num_workers;

    let mut all_slots: Vec<WorldSlot<u32>> = (0..total_worlds)
        .map(|wid| golden_slot.fork_cow_with(wid as u32).unwrap())
        .collect();

    // Compute exact deterministic reference hash for every (wid, round 0..3) on a single reference instance.
    let expected_digests: Vec<i32> = {
        let mut store = Store::new(engine.clone());
        let instance = Instance::new(&mut store, &module, &imports! {}).unwrap();
        let mut exec = WorldExecutor::from_single_instance(store, instance).unwrap();
        (0..total_worlds)
            .map(|wid| {
                exec.mount_slot(&golden_slot).unwrap();
                {
                    let (st, inst, _, _, _) = exec.parts_mut();
                    let seed_fn = inst
                        .exports
                        .get_typed_function::<i32, ()>(&*st, "seed_world")
                        .unwrap();
                    let step_fn = inst
                        .exports
                        .get_typed_function::<i32, i32>(&*st, "step_world")
                        .unwrap();
                    seed_fn.call(st, wid as i32).unwrap();
                    let _ = step_fn.call(st, (wid % 7) as i32).unwrap();
                    let _ = step_fn.call(st, ((wid * 3 + 1) % 7) as i32).unwrap();
                    step_fn.call(st, ((wid * 5 + 2) % 7) as i32).unwrap()
                }
            })
            .collect()
    };

    // Split the 2,048 WorldSlots across 4 worker threads (ONLY 4 warm WorldExecutors total!).
    // Run Round 1 (seed + step 1) on Worker t, then rotate chunks across threads for Round 2
    // and Round 3 so every WorldSlot migrates across DIFFERENT warm WorldExecutors and Stores!
    let mut chunks: Vec<Vec<WorldSlot<u32>>> = Vec::with_capacity(num_workers);
    for _ in 0..num_workers {
        let rest = all_slots.split_off(all_slots.len().saturating_sub(worlds_per_worker));
        chunks.push(rest);
    }
    chunks.reverse();

    for round in 0..3usize {
        // Rotate slot ownership across threads before Rounds 1 and 2 to prove cross-Store/cross-thread safety!
        if round > 0 {
            chunks.rotate_left(1);
        }
        let barrier = Arc::new(Barrier::new(num_workers));
        let mut handles = Vec::with_capacity(num_workers);
        for mut worker_chunk in chunks {
            let eng = engine.clone();
            let modu = module.clone();
            let bar = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                let mut store = Store::new(eng);
                let instance = Instance::new(&mut store, &modu, &imports! {}).unwrap();
                let mut exec = WorldExecutor::from_single_instance(store, instance).unwrap();
                bar.wait();

                let mut round_results = Vec::with_capacity(worker_chunk.len());
                for slot in &mut worker_chunk {
                    let wid = *slot.context();
                    let unwound = exec.mount_slot(slot).unwrap();
                    assert_eq!(unwound, 0);
                    let out = {
                        let (st, inst, _, _, _) = exec.parts_mut();
                        let seed_fn = inst
                            .exports
                            .get_typed_function::<i32, ()>(&*st, "seed_world")
                            .unwrap();
                        let step_fn = inst
                            .exports
                            .get_typed_function::<i32, i32>(&*st, "step_world")
                            .unwrap();
                        let read_fn = inst
                            .exports
                            .get_typed_function::<i32, i32>(&*st, "read_word")
                            .unwrap();
                        if round == 0 {
                            seed_fn.call(st, wid as i32).unwrap();
                            step_fn.call(st, ((wid as usize) % 7) as i32).unwrap()
                        } else if round == 1 {
                            assert_eq!(read_fn.call(st, 0).unwrap(), wid as i32);
                            step_fn
                                .call(st, (((wid as usize) * 3 + 1) % 7) as i32)
                                .unwrap()
                        } else {
                            assert_eq!(read_fn.call(st, 0).unwrap(), wid as i32);
                            step_fn
                                .call(st, (((wid as usize) * 5 + 2) % 7) as i32)
                                .unwrap()
                        }
                    };
                    *slot = exec.checkpoint_slot(wid).unwrap();
                    round_results.push((wid as usize, out));
                }
                (worker_chunk, round_results)
            }));
        }

        let mut next_chunks = Vec::with_capacity(num_workers);
        let mut final_map = vec![0i32; total_worlds];
        for h in handles {
            let (updated_chunk, res) = h.join().unwrap();
            next_chunks.push(updated_chunk);
            if round == 2 {
                for (wid, val) in res {
                    final_map[wid] = val;
                }
            }
        }
        chunks = next_chunks;
        if round == 2 {
            assert_eq!(
                final_map, expected_digests,
                "all 2,048 migrated WorldSlots across 4 warm WorldExecutors must match 100% bit-identically"
            );
        }
    }
}

#[test]
fn dynamic_side_module_dlopen_unwind_relink_and_heterogeneous_graph_switch() {
    let engine = make_dynamic_engine();
    let compile_store = Store::new(engine.clone());

    let main_mod = Module::new(
        &compile_store,
        r#"
        (module
          (import "env" "memory" (memory 2 16))
          (import "env" "__indirect_function_table" (table 2 32 funcref))
          (import "env" "__stack_pointer" (global $sp (mut i32)))
          (global $main_state (mut i32) (i32.const 100))
          (type $fn_t (func (param i32) (result i32)))

          (func $base_fn (export "base_fn") (type $fn_t) (param $x i32) (result i32)
            (global.set $main_state (i32.add (global.get $main_state) (i32.const 1)))
            (i32.add (local.get $x) (global.get $main_state))
          )
          (elem (i32.const 0) $base_fn)

          (func (export "invoke_slot") (param $slot i32) (param $arg i32) (result i32)
            (call_indirect (type $fn_t) (local.get $arg) (local.get $slot))
          )
          (func (export "write_mem") (param $off i32) (param $v i32)
            (i32.store (local.get $off) (local.get $v))
          )
          (func (export "read_mem") (param $off i32) (result i32)
            (i32.load (local.get $off))
          )
        )
        "#,
    )
    .unwrap();

    let side_a_mod = Module::new(
        &compile_store,
        r#"
        (module
          (import "env" "memory" (memory 2 16))
          (import "env" "__indirect_function_table" (table 2 32 funcref))
          (import "env" "__memory_base" (global $mbase i32))
          (import "env" "base_fn" (func $base_fn (param i32) (result i32)))
          (global $side_a_bias (mut i32) (i32.const 10))
          (data (global.get $mbase) "\2a\00\00\00")
          (func (export "side_a_compute") (param $x i32) (result i32)
            (global.set $side_a_bias (i32.add (global.get $side_a_bias) (i32.const 5)))
            (i32.add
              (call $base_fn (local.get $x))
              (i32.add (global.get $side_a_bias) (i32.load (global.get $mbase)))
            )
          )
        )
        "#,
    )
    .unwrap();

    let side_b_mod = Module::new(
        &compile_store,
        r#"
        (module
          (import "env" "memory" (memory 2 16))
          (import "env" "__indirect_function_table" (table 2 32 funcref))
          (import "env" "__memory_base" (global $mbase i32))
          (global $side_b_scale (mut i32) (i32.const 7))
          (func (export "side_b_compute") (param $x i32) (result i32)
            (global.set $side_b_scale (i32.add (global.get $side_b_scale) (i32.const 2)))
            (i32.add
              (i32.mul (local.get $x) (global.get $side_b_scale))
              (i32.load (global.get $mbase))
            )
          )
        )
        "#,
    )
    .unwrap();

    #[derive(Clone, Debug)]
    struct DlRecord {
        kind: char,
        mem_base: i32,
    }

    let load_side = |store: &mut Store,
                     main_inst: &Instance,
                     mem: &Memory,
                     tbl: &Table,
                     rec: &DlRecord|
     -> Instance {
        let mut imp = Imports::new();
        imp.define("env", "memory", mem.clone());
        imp.define("env", "__indirect_function_table", tbl.clone());
        imp.define(
            "env",
            "__memory_base",
            Global::new(store, Value::I32(rec.mem_base)).unwrap(),
        );
        if rec.kind == 'A' {
            let bf = main_inst.exports.get_function("base_fn").unwrap().clone();
            imp.define("env", "base_fn", bf);
            Instance::new(store, &side_a_mod, &imp).unwrap()
        } else {
            Instance::new(store, &side_b_mod, &imp).unwrap()
        }
    };

    let make_fresh_executor = || -> InstanceGroupMultiplexer {
        let mut store = Store::new(engine.clone());
        let (mem, _cow) = Memory::new_cow(
            &mut store,
            MemoryType::new(
                Pages::try_from_pages(2).unwrap(),
                Some(Pages::try_from_pages(16).unwrap()),
                false,
            )
            .unwrap(),
            Pages::try_from_pages(16).unwrap(),
        )
        .unwrap();
        let tbl = Table::new(
            &mut store,
            TableType::new(Type::FuncRef, 2, Some(32)),
            Value::FuncRef(None),
        )
        .unwrap();
        let sp = Global::new_mut(&mut store, Value::I32(65536)).unwrap();
        let mut imp = Imports::new();
        imp.define("env", "memory", mem.clone());
        imp.define("env", "__indirect_function_table", tbl.clone());
        imp.define("env", "__stack_pointer", sp);
        let main = Instance::new(&mut store, &main_mod, &imp).unwrap();
        InstanceGroupMultiplexer::new(store, mem, main, Vec::new(), vec![tbl]).unwrap()
    };

    let mut exec_builder = make_fresh_executor();
    // 1. Capture 1-module slot (main only, table size = 2).
    let slot_1mod: WorldSlot<Vec<DlRecord>> = exec_builder.checkpoint_slot(Vec::new()).unwrap();
    assert_eq!(slot_1mod.instance_count(), 1);

    // 2. Simulate dlopen of side_A (mem_base = 1024) + side_B (mem_base = 2048), growing table to 4
    //    and mutating side_A's active data segment word at 1024 from 42 -> 900!
    let mut recs_3mod = vec![
        DlRecord {
            kind: 'A',
            mem_base: 1024,
        },
        DlRecord {
            kind: 'B',
            mem_base: 2048,
        },
    ];
    {
        let b_main = exec_builder.main_instance().clone();
        let b_mem = exec_builder.memory().clone();
        let b_tbl = exec_builder.tables()[0].clone();
        let side_a = load_side(
            exec_builder.store_mut(),
            &b_main,
            &b_mem,
            &b_tbl,
            &recs_3mod[0],
        );
        let fa = side_a
            .exports
            .get_function("side_a_compute")
            .unwrap()
            .clone();
        let slot_a = b_tbl
            .grow(exec_builder.store_mut(), 1, Value::FuncRef(Some(fa)))
            .unwrap();
        assert_eq!(slot_a, 2);
        exec_builder.push_side_instance(side_a).unwrap();

        let side_b = load_side(
            exec_builder.store_mut(),
            &b_main,
            &b_mem,
            &b_tbl,
            &recs_3mod[1],
        );
        let fb = side_b
            .exports
            .get_function("side_b_compute")
            .unwrap()
            .clone();
        let slot_b = b_tbl
            .grow(exec_builder.store_mut(), 1, Value::FuncRef(Some(fb)))
            .unwrap();
        assert_eq!(slot_b, 3);
        exec_builder.push_side_instance(side_b).unwrap();

        // Mutate both side modules' globals AND overwrite side_A's active data word (1024 -> 900)
        // and side_B's memory word (2048 -> 77).
        let (st, main_inst, _, _, _) = exec_builder.parts_mut();
        let write_mem = main_inst
            .exports
            .get_typed_function::<(i32, i32), ()>(&*st, "write_mem")
            .unwrap();
        let invoke = main_inst
            .exports
            .get_typed_function::<(i32, i32), i32>(&*st, "invoke_slot")
            .unwrap();
        write_mem.call(st, 1024, 900).unwrap();
        write_mem.call(st, 2048, 77).unwrap();
        let _ = invoke.call(st, 2, 5).unwrap();
        let _ = invoke.call(st, 3, 4).unwrap();
    }
    let slot_3mod: WorldSlot<Vec<DlRecord>> =
        exec_builder.checkpoint_slot(recs_3mod.clone()).unwrap();
    assert_eq!(slot_3mod.instance_count(), 3);

    // Measure reference post-checkpoint outputs on `exec_builder` before dropping it!
    let (expected_a, expected_b) = {
        let (st, main_inst, _, _, _) = exec_builder.parts_mut();
        let invoke = main_inst
            .exports
            .get_typed_function::<(i32, i32), i32>(&*st, "invoke_slot")
            .unwrap();
        (invoke.call(st, 2, 10).unwrap(), invoke.call(st, 3, 10).unwrap())
    };

    // Also build a heterogeneous 2-module slot `[main, side_B]` (ordinal 1 is side_B, NOT side_A!)
    let slot_2mod_b: WorldSlot<Vec<DlRecord>> = {
        let mut eb = make_fresh_executor();
        let rec_b = DlRecord {
            kind: 'B',
            mem_base: 4096,
        };
        let eb_main = eb.main_instance().clone();
        let eb_mem = eb.memory().clone();
        let eb_tbl = eb.tables()[0].clone();
        let sb = load_side(
            eb.store_mut(),
            &eb_main,
            &eb_mem,
            &eb_tbl,
            &rec_b,
        );
        let fb = sb.exports.get_function("side_b_compute").unwrap().clone();
        let sb_slot = eb_tbl
            .grow(eb.store_mut(), 1, Value::FuncRef(Some(fb)))
            .unwrap();
        assert_eq!(sb_slot, 2);
        eb.push_side_instance(sb).unwrap();
        let (st, main_inst, _, _, _) = eb.parts_mut();
        let write_mem = main_inst
            .exports
            .get_typed_function::<(i32, i32), ()>(&*st, "write_mem")
            .unwrap();
        write_mem.call(st, 4096, 333).unwrap();
        eb.checkpoint_slot(vec![rec_b]).unwrap()
    };

    // Drop `exec_builder` completely (destroying its Store!) to prove zero dangling VMFuncRef pointers!
    drop(exec_builder);
    recs_3mod.clear();

    // Create a brand-new warm executor (`1` instance initially) and multiplex:
    //   1-mod -> 3-mod ([main, A, B]) -> 1-mod (unwind A & B + table shrink 4->2 + Store::reclaim!)
    //   -> 2-mod ([main, B] heterogeneous!) -> 3-mod ([main, A, B] unwind B at ord 1, load A & B!)
    let mut exec = make_fresh_executor();

    // Without loader, mounting 3-mod onto a 1-mod executor must fail cleanly with 0 partial mutation.
    assert!(exec.mount_slot(&slot_3mod).is_err());
    assert_eq!(exec.instance_count(), 1);
    assert_eq!(exec.tables()[0].size(exec.store()), 2);

    let loader = |store: &mut Store,
                  main_inst: &Instance,
                  _loaded_sides: &[Instance],
                  mem: &Memory,
                  tables: &[Table],
                  ctx: &Vec<DlRecord>,
                  side_idx: usize,
                  _expected_mod: Option<&Module>|
     -> Result<Instance, String> {
        Ok(load_side(store, main_inst, mem, &tables[0], &ctx[side_idx]))
    };

    // Switch 1 -> 3 (`[main, A, B]`):
    let (unwound, loaded) = exec.mount_slot_with_loader(&slot_3mod, loader).unwrap();
    assert_eq!((unwound, loaded), (0, 2));
    assert_eq!(exec.instance_count(), 3);
    assert_eq!(exec.tables()[0].size(exec.store()), 4);
    {
        let (st, main_inst, _, _, _) = exec.parts_mut();
        let read_mem = main_inst
            .exports
            .get_typed_function::<i32, i32>(&*st, "read_mem")
            .unwrap();
        // Verify active `(data ...)` initializer `42` did NOT clobber post-dlopen `900` at 1024!
        assert_eq!(read_mem.call(st, 1024).unwrap(), 900);
        let invoke = main_inst
            .exports
            .get_typed_function::<(i32, i32), i32>(&*st, "invoke_slot")
            .unwrap();
        assert_eq!(invoke.call(st, 2, 10).unwrap(), expected_a);
        assert_eq!(invoke.call(st, 3, 10).unwrap(), expected_b);
    }

    // Switch 3 -> 1 (`[main]`): unwinds 2 side modules, truncates table 4 -> 2, and reclaims StoreObjects!
    let unwound_3_to_1 = exec.mount_slot(&slot_1mod).unwrap();
    assert_eq!(unwound_3_to_1, 2);
    assert_eq!(exec.instance_count(), 1);
    assert_eq!(exec.tables()[0].size(exec.store()), 2);
    assert_eq!(exec.store().object_stats().live_instances, 1);
    {
        let (st, main_inst, _, _, _) = exec.parts_mut();
        let invoke = main_inst
            .exports
            .get_typed_function::<(i32, i32), i32>(&*st, "invoke_slot")
            .unwrap();
        // Calling slot 2 (now truncated) MUST trap cleanly with TableAccessOutOfBounds!
        assert!(invoke.call(st, 2, 10).is_err());
        assert_eq!(invoke.call(st, 0, 5).unwrap(), 106);
    }

    // Switch 1 -> 2 (`[main, B]`):
    let (u12, l12) = exec.mount_slot_with_loader(&slot_2mod_b, loader).unwrap();
    assert_eq!((u12, l12), (0, 1));
    assert_eq!(exec.instance_count(), 2);
    {
        let (st, main_inst, _, _, _) = exec.parts_mut();
        let invoke = main_inst
            .exports
            .get_typed_function::<(i32, i32), i32>(&*st, "invoke_slot")
            .unwrap();
        // 10 * (7 + 2) + 333 = 423
        assert_eq!(invoke.call(st, 2, 10).unwrap(), 423);
    }

    // Heterogeneous switch `[main, B]` -> `[main, A, B]`:
    // Ordinal 1 (`B` != `A`) must automatically unwind `B` (1 unwound) and load `A, B` (2 loaded)!
    let (u_het, l_het) = exec.mount_slot_with_loader(&slot_3mod, loader).unwrap();
    assert_eq!((u_het, l_het), (1, 2));
    assert_eq!(exec.instance_count(), 3);
    assert_eq!(exec.store().object_stats().live_instances, 3);
    {
        let (st, main_inst, _, _, _) = exec.parts_mut();
        let invoke = main_inst
            .exports
            .get_typed_function::<(i32, i32), i32>(&*st, "invoke_slot")
            .unwrap();
        assert_eq!(invoke.call(st, 2, 10).unwrap(), expected_a);
        assert_eq!(invoke.call(st, 3, 10).unwrap(), expected_b);
    }
}

#[test]
fn memory_grow_shrink_rewind_bounds_and_adversarial_store_validation() {
    let engine = make_local_cow_engine(8);
    let mut store = Store::new(engine.clone());
    let module = Module::new(&store, STANDALONE_WORLD_WAT).unwrap();
    let instance = Instance::new(&mut store, &module, &imports! {}).unwrap();
    let mut exec = WorldExecutor::from_single_instance(store, instance).unwrap();

    let base_slot = exec.checkpoint_slot(()).unwrap();
    assert_eq!(base_slot.used_pages().pages(), 2);

    // Grow by 3 pages (2 -> 5 pages) and write 0x778899aa at old boundary (2 * 65536 = 131072).
    {
        let (st, inst, _, _, _) = exec.parts_mut();
        let grow_fn = inst
            .exports
            .get_typed_function::<(i32, i32), i32>(&*st, "grow_and_write_tail")
            .unwrap();
        let read_fn = inst
            .exports
            .get_typed_function::<i32, i32>(&*st, "read_word")
            .unwrap();
        assert_eq!(grow_fn.call(st, 3, 0x7788_99aai32).unwrap(), 5);
        assert_eq!(read_fn.call(st, 131072).unwrap(), 0x7788_99aai32);
        // Growing past CowLinearMemory reservation (8 pages: 5 + 4 = 9 > 8) returns -1 cleanly!
        assert_eq!(grow_fn.call(st, 4, 0x1234).unwrap(), -1);
    }
    let grown_slot = exec.checkpoint_slot(()).unwrap();
    assert_eq!(grown_slot.used_pages().pages(), 5);

    // Rewind back to 2-page `base_slot`: reading offset 131072 MUST trap OutOfBounds, and regrowing
    // must expose fresh zero-filled pages!
    exec.mount_slot(&base_slot).unwrap();
    assert_eq!(exec.cow_memory().used_pages().pages(), 2);
    {
        let (st, inst, _, _, _) = exec.parts_mut();
        let read_fn = inst
            .exports
            .get_typed_function::<i32, i32>(&*st, "read_word")
            .unwrap();
        assert!(
            read_fn.call(st, 131072).is_err(),
            "post-shrink out-of-bounds read at page 2 must trap!"
        );
        let grow_fn = inst
            .exports
            .get_typed_function::<(i32, i32), i32>(&*st, "grow_and_write_tail")
            .unwrap();
        // Grow by 2 pages without overwriting offset 131072 + 4: verify zeroed!
        assert_eq!(grow_fn.call(st, 2, 0x1111).unwrap(), 4);
        assert_eq!(read_fn.call(st, 131076).unwrap(), 0);
    }

    // Mounting `grown_slot` (5 pages) onto an executor whose reservation is only 4 pages MUST fail
    // cleanly without mutating the target executor!
    let tight_engine = make_local_cow_engine(4);
    let mut tight_store = Store::new(tight_engine);
    let tight_mod = Module::new(&tight_store, STANDALONE_WORLD_WAT).unwrap();
    let tight_inst = Instance::new(&mut tight_store, &tight_mod, &imports! {}).unwrap();
    let mut tight_exec = WorldExecutor::from_single_instance(tight_store, tight_inst).unwrap();
    assert!(tight_exec.mount_slot(&grown_slot).is_err());
    assert_eq!(tight_exec.cow_memory().used_pages().pages(), 2);

    // Adversarial wrong-Store & non-CoW memory checks on `WorldExecutor::new`:
    let mut plain_store = Store::default();
    let plain_mem = Memory::new(
        &mut plain_store,
        MemoryType::new(Pages::ONE, Some(Pages::try_from_pages(4).unwrap()), false).unwrap(),
    )
    .unwrap();
    let plain_mod = Module::new(&plain_store, "(module)").unwrap();
    let plain_inst = Instance::new(&mut plain_store, &plain_mod, &imports! {}).unwrap();
    assert!(
        WorldExecutor::new(plain_store, plain_mem, plain_inst.clone(), Vec::new(), Vec::new())
            .is_err(),
        "non-CoW Memory must be rejected cleanly"
    );

    let mut other_store = Store::default();
    let (other_cow_mem, _cow_handle): (Memory, CowLinearMemory) = Memory::new_cow(
        &mut other_store,
        MemoryType::new(Pages::ONE, Some(Pages::try_from_pages(4).unwrap()), false).unwrap(),
        Pages::try_from_pages(4).unwrap(),
    )
    .unwrap();
    assert!(
        WorldExecutor::new(other_store, other_cow_mem, plain_inst, Vec::new(), Vec::new()).is_err(),
        "cross-Store main_instance must be rejected cleanly"
    );
}

#[test]
fn default_static_store_memory_new_cow_and_shared_snapshot_isolation() {
    // Default `Store::default()` uses `MemoryStyle::Static`. Verify `Memory::new_cow` honors
    // `MemoryStyle::Static` automatically and `WorldSlot::share_snapshot_with` isolates mutations.
    let engine = Engine::default();
    let compile_store = Store::new(engine.clone());
    let module = Module::new(
        &compile_store,
        r#"
        (module
          (import "env" "memory" (memory 1 4))
          (global $acc (mut i32) (i32.const 10))
          (func (export "mutate") (param $delta i32) (result i32)
            (i32.store (i32.const 0) (i32.add (i32.load (i32.const 0)) (local.get $delta)))
            (global.set $acc (i32.add (global.get $acc) (local.get $delta)))
            (i32.add (i32.load (i32.const 0)) (global.get $acc))
          )
        )
        "#,
    )
    .unwrap();

    let make_exec = || -> WorldExecutor {
        let mut store = Store::new(engine.clone());
        let (mem, _cow) = Memory::new_cow(
            &mut store,
            MemoryType::new(
                Pages::ONE,
                Some(Pages::try_from_pages(4).unwrap()),
                false,
            )
            .unwrap(),
            Pages::try_from_pages(4).unwrap(),
        )
        .unwrap();
        let imp = imports! {
            "env" => {
                "memory" => mem.clone(),
            }
        };
        let inst = Instance::new(&mut store, &module, &imp).unwrap();
        WorldExecutor::new(store, mem, inst, Vec::new(), Vec::new()).unwrap()
    };

    let mut exec = make_exec();
    {
        let (st, inst, _, _, _) = exec.parts_mut();
        let f = inst
            .exports
            .get_typed_function::<i32, i32>(&*st, "mutate")
            .unwrap();
        // mem[0] = 5, acc = 15 => 20
        assert_eq!(f.call(st, 5).unwrap(), 20);
    }
    let root_slot = exec.checkpoint_slot(0u32).unwrap();

    let shared_a = root_slot.share_snapshot_with(1u32);
    let shared_b = root_slot.share_snapshot_with(2u32);

    // Mutate `shared_a` heavily (+100) and verify `shared_b` and `root_slot` remain completely untouched!
    exec.mount_slot(&shared_a).unwrap();
    let res_a = {
        let (st, inst, _, _, _) = exec.parts_mut();
        let f = inst
            .exports
            .get_typed_function::<i32, i32>(&*st, "mutate")
            .unwrap();
        f.call(st, 100).unwrap()
    };
    assert_eq!(res_a, 220);

    exec.mount_slot(&shared_b).unwrap();
    let res_b = {
        let (st, inst, _, _, _) = exec.parts_mut();
        let f = inst
            .exports
            .get_typed_function::<i32, i32>(&*st, "mutate")
            .unwrap();
        f.call(st, 1).unwrap()
    };
    assert_eq!(res_b, 22);
}

#[test]
fn failed_side_module_loader_rolls_back_partial_instances_cleanly() {
    let engine = make_dynamic_engine();
    let compile_store = Store::new(engine.clone());
    let main_mod = Module::new(
        &compile_store,
        r#"(module (import "env" "memory" (memory 1 4)))"#,
    )
    .unwrap();
    let side_mod = Module::new(&compile_store, r#"(module (global (mut i32) (i32.const 1)))"#).unwrap();

    let make_exec = || -> WorldExecutor {
        let mut store = Store::new(engine.clone());
        let (mem, _) = Memory::new_cow(
            &mut store,
            MemoryType::new(Pages::ONE, Some(Pages::try_from_pages(4).unwrap()), false).unwrap(),
            Pages::try_from_pages(4).unwrap(),
        )
        .unwrap();
        let imp = imports! { "env" => { "memory" => mem.clone() } };
        let main = Instance::new(&mut store, &main_mod, &imp).unwrap();
        WorldExecutor::new(store, mem, main, Vec::new(), Vec::new()).unwrap()
    };

    let slot_3 = {
        let mut eb = make_exec();
        let s1 = Instance::new(eb.store_mut(), &side_mod, &imports! {}).unwrap();
        let s2 = Instance::new(eb.store_mut(), &side_mod, &imports! {}).unwrap();
        eb.push_side_instance(s1).unwrap();
        eb.push_side_instance(s2).unwrap();
        eb.checkpoint_slot(()).unwrap()
    };

    let mut target = make_exec();
    let base_slot = target.checkpoint_slot(()).unwrap();

    // Succeed on side_idx == 0, fail on side_idx == 1: side_idx 0 must be rolled back & reclaimed!
    let err = target
        .mount_slot_with_loader(&slot_3, |store, _, _, _, _, _, side_idx, _| {
            if side_idx == 0 {
                Ok(Instance::new(store, &side_mod, &imports! {}).unwrap())
            } else {
                Err("simulated side_idx=1 dlopen failure".to_string())
            }
        })
        .unwrap_err();
    assert!(err.contains("simulated side_idx=1 dlopen failure"));
    assert_eq!(target.instance_count(), 1);
    assert_eq!(target.store().object_stats().live_instances, 1);

    // Executor must remain cleanly usable afterward.
    assert_eq!(target.mount_slot(&base_slot).unwrap(), 0);
}

#[test]
fn pooled_checkpoints_hold_full_world_state_until_the_last_copy_is_released() {
    let mut store = Store::new(make_local_cow_engine(8));
    let module = Module::new(&store, STANDALONE_WORLD_WAT).expect("fixture");
    let instance = Instance::new(&mut store, &module, &imports! {}).expect("instance");
    let seed = instance
        .exports
        .get_typed_function::<i32, ()>(&store, "seed_world")
        .expect("seed");
    let step = instance
        .exports
        .get_typed_function::<i32, i32>(&store, "step_world")
        .expect("step");
    let mut exec = WorldExecutor::from_single_instance(store, instance).expect("executor");
    let mut pool = wasmer_engine::CowSnapshotPool::new(1, Pages::try_from_pages(8).expect("pages"))
        .expect("pool");
    seed.call(exec.store_mut(), 17).expect("initialize");
    let slot = exec
        .checkpoint_slot_in(&mut pool, 17_u32)
        .expect("capture")
        .expect("slot");
    let addr = slot.memory().base_ptr();
    let next = step.call(exec.store_mut(), 1).expect("step");
    let branch = slot.clone();
    drop(slot);
    assert!(
        exec.checkpoint_slot_in(&mut pool, 22_u32)
            .expect("busy")
            .is_none()
    );
    let branch = thread::spawn(move || {
        assert_eq!(*branch.context(), 17);
        assert_eq!(&branch.memory().as_slice()[0..4], &17_u32.to_le_bytes());
        branch
    })
    .join()
    .expect("worker");
    exec.mount_slot(&branch).expect("restore");
    assert_eq!(step.call(exec.store_mut(), 1).expect("step"), next);
    drop(branch);
    let updated = exec
        .checkpoint_slot_in(&mut pool, 22_u32)
        .expect("capture")
        .expect("reuse");
    assert_eq!(addr, updated.memory().base_ptr());
    assert_eq!(*updated.context(), 22);
    let again = step.call(exec.store_mut(), 2).expect("step");
    drop(pool);
    exec.mount_slot(&updated).expect("still live");
    assert_eq!(step.call(exec.store_mut(), 2).expect("step"), again);
}
