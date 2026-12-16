#![cfg(all(feature = "sys", feature = "wat"))]

use std::collections::BTreeMap;

use wasmer_engine::sys::{BaseTunables, NativeEngineExt};
use wasmer_engine::{
    CHECKPOINT_CHUNK_SIZE, CheckpointCompression, Engine, Global, Imports, IncrementalWorldDelta,
    Instance, InstanceGroupMultiplexer, Memory, MemoryStyle, MemoryType, Module, Pages, Store,
    Table, TableType, Type, Value, WORLD_CHECKPOINT_FORMAT_VERSION, WORLD_CHECKPOINT_MAGIC,
    WORLD_DELTA_MAGIC, WorldCheckpointArchive, WorldExecutor, WorldSlot,
    compute_slot_memory_group_digest, imports,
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

#[derive(Clone, Debug, PartialEq, Eq)]
struct SimKernelContext {
    turn: u32,
    rng_seed: u64,
    vfs_files: BTreeMap<String, Vec<u8>>,
    loaded_libs: Vec<(char, i32, u32)>, // (kind, mem_base, table_slot)
}

impl SimKernelContext {
    fn encode(&self) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        out.extend_from_slice(&self.turn.to_le_bytes());
        out.extend_from_slice(&self.rng_seed.to_le_bytes());
        out.extend_from_slice(&(self.vfs_files.len() as u32).to_le_bytes());
        for (k, v) in &self.vfs_files {
            out.extend_from_slice(&(k.len() as u32).to_le_bytes());
            out.extend_from_slice(k.as_bytes());
            out.extend_from_slice(&(v.len() as u32).to_le_bytes());
            out.extend_from_slice(v);
        }
        out.extend_from_slice(&(self.loaded_libs.len() as u32).to_le_bytes());
        for &(kind, mbase, tslot) in &self.loaded_libs {
            out.push(kind as u8);
            out.extend_from_slice(&mbase.to_le_bytes());
            out.extend_from_slice(&tslot.to_le_bytes());
        }
        Ok(out)
    }

    fn decode(bytes: &[u8]) -> Result<Self, String> {
        let mut pos = 0usize;
        let take = |pos: &mut usize, n: usize| -> Result<&[u8], String> {
            if *pos + n > bytes.len() {
                return Err("truncated SimKernelContext".to_string());
            }
            let s = &bytes[*pos..*pos + n];
            *pos += n;
            Ok(s)
        };
        let turn = u32::from_le_bytes(take(&mut pos, 4)?.try_into().unwrap());
        let rng_seed = u64::from_le_bytes(take(&mut pos, 8)?.try_into().unwrap());
        let fcount = u32::from_le_bytes(take(&mut pos, 4)?.try_into().unwrap()) as usize;
        let mut vfs_files = BTreeMap::new();
        for _ in 0..fcount {
            let klen = u32::from_le_bytes(take(&mut pos, 4)?.try_into().unwrap()) as usize;
            let k = std::str::from_utf8(take(&mut pos, klen)?)
                .map_err(|e| e.to_string())?
                .to_string();
            let vlen = u32::from_le_bytes(take(&mut pos, 4)?.try_into().unwrap()) as usize;
            let v = take(&mut pos, vlen)?.to_vec();
            vfs_files.insert(k, v);
        }
        let lcount = u32::from_le_bytes(take(&mut pos, 4)?.try_into().unwrap()) as usize;
        let mut loaded_libs = Vec::with_capacity(lcount);
        for _ in 0..lcount {
            let kind = take(&mut pos, 1)?[0] as char;
            let mbase = i32::from_le_bytes(take(&mut pos, 4)?.try_into().unwrap());
            let tslot = u32::from_le_bytes(take(&mut pos, 4)?.try_into().unwrap());
            loaded_libs.push((kind, mbase, tslot));
        }
        if pos != bytes.len() {
            return Err("trailing bytes in SimKernelContext".to_string());
        }
        Ok(Self {
            turn,
            rng_seed,
            vfs_files,
            loaded_libs,
        })
    }
}

const MULTI_MAIN_WAT: &str = r#"
(module
  (import "env" "memory" (memory 16 64))
  (import "env" "__indirect_function_table" (table 4 64 funcref))
  (import "env" "__stack_pointer" (global $sp (mut i32)))
  ;; Internal non-exported mutable globals (e.g. allocator & runtime state)
  (global $main_acc (mut i64) (i64.const 1000))
  (global $main_step (mut i32) (i32.const 0))
  (type $fn_t (func (param i32) (result i32)))

  (func $base_fn (export "base_fn") (type $fn_t) (param $x i32) (result i32)
    (global.set $main_step (i32.add (global.get $main_step) (i32.const 1)))
    (global.set $main_acc (i64.add (global.get $main_acc) (i64.extend_i32_s (local.get $x))))
    (i32.add
      (i32.wrap_i64 (global.get $main_acc))
      (i32.mul (global.get $main_step) (i32.const 13))
    )
  )
  (elem (i32.const 0) $base_fn)

  (func (export "invoke_slot") (param $slot i32) (param $arg i32) (result i32)
    (call_indirect (type $fn_t) (local.get $arg) (local.get $slot))
  )
  (func (export "write_word") (param $off i32) (param $v i32)
    (i32.store (local.get $off) (local.get $v))
  )
  (func (export "read_word") (param $off i32) (result i32)
    (i32.load (local.get $off))
  )
  (func (export "fill_range") (param $off i32) (param $byte i32) (param $len i32)
    (memory.fill (local.get $off) (local.get $byte) (local.get $len))
  )
  (func (export "grow_mem") (param $delta i32) (result i32)
    (memory.grow (local.get $delta))
  )
)
"#;

const MULTI_SIDE_A_WAT: &str = r#"
(module
  (import "env" "memory" (memory 16 64))
  (import "env" "__indirect_function_table" (table 4 64 funcref))
  (import "env" "__memory_base" (global $mbase i32))
  (import "env" "base_fn" (func $base_fn (param i32) (result i32)))
  (global $side_a_state (mut i32) (i32.const 50))
  (data (global.get $mbase) "WASMER_SIDE_A_DATA_SEGMENT_V1\00")

  (func (export "side_a_run") (param $x i32) (result i32)
    (global.set $side_a_state (i32.add (global.get $side_a_state) (i32.const 7)))
    (i32.store (i32.add (global.get $mbase) (i32.const 64)) (global.get $side_a_state))
    (i32.add
      (call $base_fn (local.get $x))
      (i32.xor (global.get $side_a_state) (i32.load (global.get $mbase)))
    )
  )
)
"#;

const MULTI_SIDE_B_WAT: &str = r#"
(module
  (import "env" "memory" (memory 16 64))
  (import "env" "__indirect_function_table" (table 4 64 funcref))
  (import "env" "__memory_base" (global $mbase i32))
  (global $side_b_mul (mut i32) (i32.const 11))
  (global $side_b_bias (mut f64) (f64.const 3.5))

  (func (export "side_b_run") (param $x i32) (result i32)
    (global.set $side_b_mul (i32.add (global.get $side_b_mul) (i32.const 3)))
    (global.set $side_b_bias (f64.add (global.get $side_b_bias) (f64.const 1.25)))
    (i32.store (global.get $mbase) (global.get $side_b_mul))
    (i32.add
      (i32.mul (local.get $x) (global.get $side_b_mul))
      (i32.trunc_f64_s (global.get $side_b_bias))
    )
  )
)
"#;

fn instantiate_side_module(
    store: &mut Store,
    main_inst: &Instance,
    mem: &Memory,
    tbl: &Table,
    side_a_mod: &Module,
    side_b_mod: &Module,
    kind: char,
    mem_base: i32,
) -> Instance {
    let mut imp = Imports::new();
    imp.define("env", "memory", mem.clone());
    imp.define("env", "__indirect_function_table", tbl.clone());
    imp.define(
        "env",
        "__memory_base",
        Global::new(store, Value::I32(mem_base)).unwrap(),
    );
    if kind == 'A' {
        let bf = main_inst.exports.get_function("base_fn").unwrap().clone();
        imp.define("env", "base_fn", bf);
        Instance::new(store, side_a_mod, &imp).unwrap()
    } else {
        Instance::new(store, side_b_mod, &imp).unwrap()
    }
}

fn boot_blank_executor(engine: &Engine, main_mod: &Module) -> InstanceGroupMultiplexer {
    let mut store = Store::new(engine.clone());
    let (mem, _cow) = Memory::new_cow(
        &mut store,
        MemoryType::new(
            Pages::try_from_pages(16).unwrap(),
            Some(Pages::try_from_pages(64).unwrap()),
            false,
        )
        .unwrap(),
        Pages::try_from_pages(64).unwrap(),
    )
    .unwrap();
    let tbl = Table::new(
        &mut store,
        TableType::new(Type::FuncRef, 4, Some(64)),
        Value::FuncRef(None),
    )
    .unwrap();
    let sp = Global::new_mut(&mut store, Value::I32(524_288)).unwrap();
    let mut main_imp = Imports::new();
    main_imp.define("env", "memory", mem.clone());
    main_imp.define("env", "__indirect_function_table", tbl.clone());
    main_imp.define("env", "__stack_pointer", sp);
    let main_inst = Instance::new(&mut store, main_mod, &main_imp).unwrap();
    WorldExecutor::new(store, mem, main_inst, Vec::new(), vec![tbl]).unwrap()
}

#[test]
fn multi_instance_disk_persistence_across_engine_drop_and_all_compression_tiers() {
    let tmp = tempfile::tempdir().unwrap();
    let main_wasmu = tmp.path().join("main.wasmu");
    let side_a_wasmu = tmp.path().join("side_a.wasmu");
    let side_b_wasmu = tmp.path().join("side_b.wasmu");

    let wchk_none = tmp.path().join("runtime_none.wchk");
    let wchk_lz4 = tmp.path().join("runtime_lz4.wchk");
    let wchk_zlib = tmp.path().join("runtime_zlib.wchk");

    let (orig_mem_bytes, expected_post_restore_results, canonical_world_digest);
    {
        let engine = make_dynamic_engine();
        let cstore = Store::new(engine.clone());
        let main_mod = Module::new(&cstore, MULTI_MAIN_WAT).unwrap();
        let side_a_mod = Module::new(&cstore, MULTI_SIDE_A_WAT).unwrap();
        let side_b_mod = Module::new(&cstore, MULTI_SIDE_B_WAT).unwrap();

        main_mod.serialize_to_file(&main_wasmu).unwrap();
        side_a_mod.serialize_to_file(&side_a_wasmu).unwrap();
        side_b_mod.serialize_to_file(&side_b_wasmu).unwrap();

        let mut exec = boot_blank_executor(&engine, &main_mod);

        // Dynamically load (`dlopen`) Side A and Side B, growing `__indirect_function_table`
        // from 4 -> 10 slots and writing sparse structured data across the 1 MiB (16-page) heap.
        let mut ctx = SimKernelContext {
            turn: 3,
            rng_seed: 0xDEAD_BEEF_CAFE_BABE,
            vfs_files: BTreeMap::from([
                ("/world/state.db".to_string(), vec![0x42; 512]),
                ("/world/meta.json".to_string(), br#"{"epoch":3}"#.to_vec()),
            ]),
            loaded_libs: vec![('A', 65_536, 4), ('B', 131_072, 7)],
        };
        {
            let mem = exec.memory().clone();
            let tbl = exec.tables()[0].clone();
            let main_inst = exec.main_instance().clone();
            let side_a = instantiate_side_module(
                exec.store_mut(),
                &main_inst,
                &mem,
                &tbl,
                &side_a_mod,
                &side_b_mod,
                'A',
                65_536,
            );
            let side_b = instantiate_side_module(
                exec.store_mut(),
                &main_inst,
                &mem,
                &tbl,
                &side_a_mod,
                &side_b_mod,
                'B',
                131_072,
            );
            let grown_base = tbl.grow(exec.store_mut(), 6, Value::FuncRef(None)).unwrap();
            assert_eq!(grown_base, 4);
            let fa = side_a.exports.get_function("side_a_run").unwrap().clone();
            let fb = side_b.exports.get_function("side_b_run").unwrap().clone();
            tbl.set(exec.store_mut(), 4, Value::FuncRef(Some(fa))).unwrap();
            tbl.set(exec.store_mut(), 7, Value::FuncRef(Some(fb))).unwrap();
            exec.sync_side_instances(vec![side_a, side_b]).unwrap();
        }

        // Populate realistic structured text/table words across 6 non-zero 4 KiB pages out of 256
        // total 4 KiB pages (1 MiB committed), leaving 250 chunks zero!
        {
            let (st, main_inst, _, _, _) = exec.parts_mut();
            let fill = main_inst
                .exports
                .get_typed_function::<(i32, i32, i32), ()>(&*st, "fill_range")
                .unwrap();
            let write_w = main_inst
                .exports
                .get_typed_function::<(i32, i32), ()>(&*st, "write_word")
                .unwrap();
            let invoke = main_inst
                .exports
                .get_typed_function::<(i32, i32), i32>(&*st, "invoke_slot")
                .unwrap();
            for i in 0..2_048i32 {
                // Multi-symbol ASCII-like structured words where Huffman + LZ77 (Zlib) outperforms pure LZ4
                let w = 0x6162_6364i32.wrapping_add((i % 29) * 0x0102_0304) ^ ((i % 7) << 8);
                write_w.call(st, 8_192 + i * 4, w).unwrap();
            }
            fill.call(st, 524_288, 0xCD, 4_096).unwrap();
            let _ = invoke.call(st, 4, 19).unwrap();
            let _ = invoke.call(st, 7, 23).unwrap();
        }
        ctx.turn = 4;

        let slot = exec.checkpoint_slot(ctx).unwrap();
        orig_mem_bytes = slot.memory().as_slice().to_vec();
        assert_eq!(orig_mem_bytes.len(), 16 * 65_536); // 1 MiB committed

        // Save across all 3 compression tiers.
        let arch_none = slot
            .save_checkpoint_to_file(&wchk_none, &engine, CheckpointCompression::None, |c| {
                c.encode()
            })
            .unwrap();
        let arch_lz4 = slot
            .save_checkpoint_to_file(&wchk_lz4, &engine, CheckpointCompression::Lz4Fast, |c| {
                c.encode()
            })
            .unwrap();
        let arch_zlib = slot
            .save_checkpoint_to_file(&wchk_zlib, &engine, CheckpointCompression::Zlib, |c| {
                c.encode()
            })
            .unwrap();

        // Verify CHK-15 sparse zero-page elision & lossless compression ratios!
        assert!(
            arch_none.header().non_zero_chunks < 16,
            "sparse elision must skip the >240 untouched zero 4 KiB chunks (got {})",
            arch_none.header().non_zero_chunks
        );
        assert!(
            arch_none.byte_len() < 80_000,
            "sparse uncompressed archive ({}) must be << 1 MiB raw memory",
            arch_none.byte_len()
        );
        assert!(
            arch_lz4.header().compressed_memory_bytes < arch_none.header().uncompressed_sparse_bytes,
            "Lz4Fast ({}) must compress repetitive heap chunks below raw sparse ({})",
            arch_lz4.header().compressed_memory_bytes,
            arch_none.header().uncompressed_sparse_bytes
        );
        assert!(
            arch_zlib.header().compressed_memory_bytes <= arch_lz4.header().compressed_memory_bytes,
            "Zlib ({}) must achieve >= Lz4Fast ({}) compression density",
            arch_zlib.header().compressed_memory_bytes,
            arch_lz4.header().compressed_memory_bytes
        );

        // Canonical world_state_digest and memory_group_digest must match across ALL compression modes!
        assert_eq!(
            arch_none.header().memory_group_digest,
            arch_lz4.header().memory_group_digest
        );
        assert_eq!(
            arch_lz4.header().memory_group_digest,
            arch_zlib.header().memory_group_digest
        );
        assert_eq!(
            arch_none.header().world_state_digest,
            arch_zlib.header().world_state_digest
        );
        canonical_world_digest = arch_lz4.header().world_state_digest;

        // Record reference continuation execution on the original live executor BEFORE dropping everything!
        let r0 = {
            let (st, main_inst, _, _, _) = exec.parts_mut();
            let invoke = main_inst
                .exports
                .get_typed_function::<(i32, i32), i32>(&*st, "invoke_slot")
                .unwrap();
            let read_w = main_inst
                .exports
                .get_typed_function::<i32, i32>(&*st, "read_word")
                .unwrap();
            (
                invoke.call(st, 0, 11).unwrap(),
                invoke.call(st, 4, 29).unwrap(),
                invoke.call(st, 7, 31).unwrap(),
                read_w.call(st, 8_192).unwrap(),
                read_w.call(st, 524_288).unwrap(),
            )
        };
        expected_post_restore_results = r0;
        // Original Engine, Store, Modules, WorldExecutor, and WorldSlot are ALL dropped here!
    }

    // Cold-boot a brand-new Engine + Store from `.wasmu` + `.wchk` files on disk for every tier!
    for path in [&wchk_none, &wchk_lz4, &wchk_zlib] {
        let fresh_engine = make_dynamic_engine();
        let loader_store = Store::new(fresh_engine.clone());
        let main_mod = unsafe { Module::deserialize_from_file(&loader_store, &main_wasmu) }.unwrap();
        let side_a_mod =
            unsafe { Module::deserialize_from_file(&loader_store, &side_a_wasmu) }.unwrap();
        let side_b_mod =
            unsafe { Module::deserialize_from_file(&loader_store, &side_b_wasmu) }.unwrap();
        drop(loader_store);

        let loaded_arch = WorldCheckpointArchive::load_from_file(path).unwrap();
        assert_eq!(loaded_arch.header().format_version, WORLD_CHECKPOINT_FORMAT_VERSION);
        assert_eq!(loaded_arch.header().world_state_digest, canonical_world_digest);
        assert_eq!(loaded_arch.header().instance_signatures.len(), 3);

        let restored_slot: WorldSlot<SimKernelContext> = loaded_arch
            .restore(
                &fresh_engine,
                Some(Pages::try_from_pages(64).unwrap()),
                SimKernelContext::decode,
            )
            .unwrap();

        assert_eq!(restored_slot.memory().as_slice(), orig_mem_bytes.as_slice());
        assert_eq!(restored_slot.context().turn, 4);
        assert_eq!(
            restored_slot.context().vfs_files.get("/world/state.db").unwrap().len(),
            512
        );

        let mut fresh_exec = boot_blank_executor(&fresh_engine, &main_mod);
        let (unwound, loaded) = fresh_exec
            .mount_slot_with_loader(
                &restored_slot,
                |store, main_inst, _sides, mem, tables, ctx, side_idx, _expected_mod| {
                    let (kind, mbase, _slot) = ctx.loaded_libs[side_idx];
                    Ok(instantiate_side_module(
                        store,
                        main_inst,
                        mem,
                        &tables[0],
                        &side_a_mod,
                        &side_b_mod,
                        kind,
                        mbase,
                    ))
                },
            )
            .unwrap();
        assert_eq!((unwound, loaded), (0, 2));

        let actual = {
            let (st, main_inst, _, _, _) = fresh_exec.parts_mut();
            let invoke = main_inst
                .exports
                .get_typed_function::<(i32, i32), i32>(&*st, "invoke_slot")
                .unwrap();
            let read_w = main_inst
                .exports
                .get_typed_function::<i32, i32>(&*st, "read_word")
                .unwrap();
            (
                invoke.call(st, 0, 11).unwrap(),
                invoke.call(st, 4, 29).unwrap(),
                invoke.call(st, 7, 31).unwrap(),
                read_w.call(st, 8_192).unwrap(),
                read_w.call(st, 524_288).unwrap(),
            )
        };
        assert_eq!(
            actual, expected_post_restore_results,
            "cold-restored multi-instance runtime image from `{}` must execute bit-identically",
            path.display()
        );
    }
}

#[test]
fn incremental_delta_chain_under_5_percent_payload_with_zeroed_pages_memory_grow_and_dlopen() {
    let tmp = tempfile::tempdir().unwrap();
    let engine = make_dynamic_engine();
    let cstore = Store::new(engine.clone());
    let main_mod = Module::new(&cstore, MULTI_MAIN_WAT).unwrap();
    let side_a_mod = Module::new(&cstore, MULTI_SIDE_A_WAT).unwrap();
    let side_b_mod = Module::new(&cstore, MULTI_SIDE_B_WAT).unwrap();

    let mut exec = boot_blank_executor(&engine, &main_mod);

    // Grow memory to 32 pages (2 MiB) and populate 200 KB of baseline heap data + Side A loaded.
    let mut ctx0 = SimKernelContext {
        turn: 0,
        rng_seed: 100,
        vfs_files: BTreeMap::from([("/world/wal".to_string(), vec![1, 2, 3, 4])]),
        loaded_libs: vec![('A', 65_536, 4)],
    };
    {
        let mem = exec.memory().clone();
        let tbl = exec.tables()[0].clone();
        let main_inst = exec.main_instance().clone();
        let side_a = instantiate_side_module(
            exec.store_mut(),
            &main_inst,
            &mem,
            &tbl,
            &side_a_mod,
            &side_b_mod,
            'A',
            65_536,
        );
        tbl.grow(exec.store_mut(), 4, Value::FuncRef(None)).unwrap();
        let fa = side_a.exports.get_function("side_a_run").unwrap().clone();
        tbl.set(exec.store_mut(), 4, Value::FuncRef(Some(fa))).unwrap();
        exec.sync_side_instances(vec![side_a]).unwrap();

        let (st, main_inst, _, _, _) = exec.parts_mut();
        let grow = main_inst
            .exports
            .get_typed_function::<i32, i32>(&*st, "grow_mem")
            .unwrap();
        let fill = main_inst
            .exports
            .get_typed_function::<(i32, i32, i32), ()>(&*st, "fill_range")
            .unwrap();
        let write_w = main_inst
            .exports
            .get_typed_function::<(i32, i32), ()>(&*st, "write_word")
            .unwrap();
        assert_eq!(grow.call(st, 16).unwrap(), 16); // 16 -> 32 pages (2 MiB)
        // Populate pseudo-structured pages across [262_144 .. 466_944) (50 chunks = 200 KiB)
        for i in 0..50_000i32 {
            write_w.call(st, 262_144 + i * 4, i.wrapping_mul(0x1357_9BDF)).unwrap();
        }
        // Populate chunk #150 (`150 * 4096 = 614_400`) with non-zero bytes so Delta 2 can zero it!
        fill.call(st, 614_400, 0x7E, 4_096).unwrap();
    }
    let base_slot = exec.checkpoint_slot(ctx0.clone()).unwrap();
    let full_mem_len = base_slot.memory().byte_len();
    assert_eq!(full_mem_len, 32 * 65_536); // 2,097,152 bytes

    // Turn 1 -> Delta 1: touch only 2 4 KiB chunks + 1 cross-module indirect call.
    {
        let (st, main_inst, _, _, _) = exec.parts_mut();
        let write_w = main_inst
            .exports
            .get_typed_function::<(i32, i32), ()>(&*st, "write_word")
            .unwrap();
        let invoke = main_inst
            .exports
            .get_typed_function::<(i32, i32), i32>(&*st, "invoke_slot")
            .unwrap();
        write_w.call(st, 262_144 + 128, 0x1122_3344).unwrap();
        let _ = invoke.call(st, 4, 15).unwrap(); // also updates Side A's 4 KiB page at 65_536
    }
    ctx0.turn = 1;
    ctx0.vfs_files.insert("/world/turn1".to_string(), vec![9; 32]);
    let slot1 = exec.checkpoint_slot(ctx0.clone()).unwrap();
    let delta1 = slot1
        .diff_from_parent(&base_slot, &engine, CheckpointCompression::Lz4Fast, |c| {
            c.encode()
        })
        .unwrap();
    assert_eq!(delta1.header().dirty_chunks, 2);
    assert_eq!(delta1.header().zeroed_chunks, 0);
    assert!(
        delta1.byte_len() < full_mem_len / 50,
        "Delta1 ({} bytes) must be well under 5% (actually <2%) of 2 MiB full memory ({full_mem_len})",
        delta1.byte_len()
    );

    // Turn 2 -> Delta 2: zero out chunk #150 (`614_400..618_496`) + update globals.
    {
        let (st, main_inst, _, _, _) = exec.parts_mut();
        let fill = main_inst
            .exports
            .get_typed_function::<(i32, i32, i32), ()>(&*st, "fill_range")
            .unwrap();
        let invoke = main_inst
            .exports
            .get_typed_function::<(i32, i32), i32>(&*st, "invoke_slot")
            .unwrap();
        fill.call(st, 614_400, 0x00, 4_096).unwrap();
        let _ = invoke.call(st, 0, 7).unwrap();
    }
    ctx0.turn = 2;
    let slot2 = exec.checkpoint_slot(ctx0.clone()).unwrap();
    let delta2 = slot2
        .diff_from_parent(&slot1, &engine, CheckpointCompression::Zlib, |c| c.encode())
        .unwrap();
    assert_eq!(
        delta2.header().zeroed_chunks,
        1,
        "chunk #150 zeroing must be recorded with 0 payload bytes in zeroed_chunks"
    );
    assert_eq!(delta2.header().dirty_chunks, 0);

    // Turn 3 -> Delta 3: `memory.grow` from 32 -> 40 pages (2.5 MiB), write grown tail page,
    // AND dynamically `dlopen` Side B (`2 -> 3` instances)!
    {
        let mem = exec.memory().clone();
        let tbl = exec.tables()[0].clone();
        let main_inst = exec.main_instance().clone();
        let side_b = instantiate_side_module(
            exec.store_mut(),
            &main_inst,
            &mem,
            &tbl,
            &side_a_mod,
            &side_b_mod,
            'B',
            131_072,
        );
        let base_slot_idx = tbl.grow(exec.store_mut(), 4, Value::FuncRef(None)).unwrap();
        let fb = side_b.exports.get_function("side_b_run").unwrap().clone();
        tbl.set(exec.store_mut(), base_slot_idx, Value::FuncRef(Some(fb)))
            .unwrap();
        let mut new_sides = exec.side_instances().to_vec();
        new_sides.push(side_b);
        exec.sync_side_instances(new_sides).unwrap();
        ctx0.loaded_libs.push(('B', 131_072, base_slot_idx));

        let (st, main_inst, _, _, _) = exec.parts_mut();
        let grow = main_inst
            .exports
            .get_typed_function::<i32, i32>(&*st, "grow_mem")
            .unwrap();
        let write_w = main_inst
            .exports
            .get_typed_function::<(i32, i32), ()>(&*st, "write_word")
            .unwrap();
        let invoke = main_inst
            .exports
            .get_typed_function::<(i32, i32), i32>(&*st, "invoke_slot")
            .unwrap();
        assert_eq!(grow.call(st, 8).unwrap(), 32); // 32 -> 40 pages
        write_w.call(st, 39 * 65_536 + 2048, 0x7788_99AA).unwrap();
        let _ = invoke.call(st, base_slot_idx as i32, 41).unwrap();
    }
    ctx0.turn = 3;
    let slot3 = exec.checkpoint_slot(ctx0.clone()).unwrap();
    let delta3 = slot3
        .diff_from_parent(&slot2, &engine, CheckpointCompression::Lz4Fast, |c| {
            c.encode()
        })
        .unwrap();
    assert_eq!(delta3.header().parent_used_pages.pages(), 32);
    assert_eq!(delta3.header().child_used_pages.pages(), 40);
    assert_eq!(delta3.header().child_instance_signatures.len(), 3);

    // Persist Base + Delta1 + Delta2 + Delta3 to disk, reload from bytes/files, and reconstruct!
    let base_path = tmp.path().join("base.wchk");
    let d1_path = tmp.path().join("d1.wdlt");
    let d2_path = tmp.path().join("d2.wdlt");
    let d3_path = tmp.path().join("d3.wdlt");

    base_slot
        .save_checkpoint_to_file(&base_path, &engine, CheckpointCompression::Zlib, |c| {
            c.encode()
        })
        .unwrap();
    delta1.save_to_file(&d1_path).unwrap();
    delta2.save_to_file(&d2_path).unwrap();
    delta3.save_to_file(&d3_path).unwrap();

    let cap = Some(Pages::try_from_pages(64).unwrap());
    let r_base =
        WorldSlot::load_checkpoint_from_file(&base_path, &engine, cap, SimKernelContext::decode)
            .unwrap();
    let r_d1 = IncrementalWorldDelta::load_from_file(&d1_path).unwrap();
    let r_d2 = IncrementalWorldDelta::load_from_file(&d2_path).unwrap();
    let r_d3 = IncrementalWorldDelta::load_from_file(&d3_path).unwrap();

    let r_slot1 = r_base
        .apply_delta(&r_d1, &engine, cap, SimKernelContext::decode)
        .unwrap();
    assert_eq!(r_slot1.memory().as_slice(), slot1.memory().as_slice());

    let r_slot2 = r_slot1
        .apply_delta(&r_d2, &engine, cap, SimKernelContext::decode)
        .unwrap();
    assert_eq!(r_slot2.memory().as_slice(), slot2.memory().as_slice());
    assert!(
        r_slot2.memory().as_slice()[614_400..614_400 + CHECKPOINT_CHUNK_SIZE]
            .iter()
            .all(|&b| b == 0)
    );

    let r_slot3 = r_slot2
        .apply_delta(&r_d3, &engine, cap, SimKernelContext::decode)
        .unwrap();
    assert_eq!(r_slot3.used_pages().pages(), 40);
    assert_eq!(r_slot3.memory().as_slice(), slot3.memory().as_slice());
    assert_eq!(r_slot3.group(), slot3.group());
    assert_eq!(r_slot3.context(), slot3.context());

    // Force an explicit fresh memory+group digest scan on a cloned fresh buffer to verify 100%
    // cryptographic agreement with `delta3.header().child_memory_group_digest`.
    let fresh_audit_slot = WorldSlot::new(
        r_slot3.memory().clone(),
        r_slot3.group().clone(),
        r_slot3.context().clone(),
    );
    assert_eq!(
        compute_slot_memory_group_digest(&fresh_audit_slot),
        r_d3.header().child_memory_group_digest
    );

    // Mount `r_slot3` onto a brand-new `WorldExecutor` and verify live execution matches `exec`!
    let expected_live = {
        let b_slot = slot3.context().loaded_libs[1].2 as i32;
        let (st, main_inst, _, _, _) = exec.parts_mut();
        let invoke = main_inst
            .exports
            .get_typed_function::<(i32, i32), i32>(&*st, "invoke_slot")
            .unwrap();
        let read_w = main_inst
            .exports
            .get_typed_function::<i32, i32>(&*st, "read_word")
            .unwrap();
        (
            invoke.call(st, 4, 9).unwrap(),
            invoke.call(st, b_slot, 12).unwrap(),
            read_w.call(st, 39 * 65_536 + 2048).unwrap(),
        )
    };

    let mut fresh_exec = boot_blank_executor(&engine, &main_mod);
    fresh_exec
        .mount_slot_with_loader(
            &r_slot3,
            |store, main_inst, _sides, mem, tables, ctx, side_idx, _expected_mod| {
                let (kind, mbase, _) = ctx.loaded_libs[side_idx];
                Ok(instantiate_side_module(
                    store,
                    main_inst,
                    mem,
                    &tables[0],
                    &side_a_mod,
                    &side_b_mod,
                    kind,
                    mbase,
                ))
            },
        )
        .unwrap();
    let actual_live = {
        let b_slot = r_slot3.context().loaded_libs[1].2 as i32;
        let (st, main_inst, _, _, _) = fresh_exec.parts_mut();
        let invoke = main_inst
            .exports
            .get_typed_function::<(i32, i32), i32>(&*st, "invoke_slot")
            .unwrap();
        let read_w = main_inst
            .exports
            .get_typed_function::<i32, i32>(&*st, "read_word")
            .unwrap();
        (
            invoke.call(st, 4, 9).unwrap(),
            invoke.call(st, b_slot, 12).unwrap(),
            read_w.call(st, 39 * 65_536 + 2048).unwrap(),
        )
    };
    assert_eq!(actual_live, expected_live);
}

#[test]
fn lz4_and_zlib_roundtrip_overlapping_rle_high_entropy_and_zero_page_memories() {
    // Exercise 0-page memory AND 4-page memory containing both high-entropy PRNG blocks and
    // overlapping periodic RLE runs (periods 1, 2, 3, 4, 7 spanning >128 KiB).
    let engine = make_local_cow_engine(16);
    let store0 = Store::new(engine.clone());
    let zero_mod = Module::new(
        &store0,
        r#"(module (memory (export "memory") 0 4) (global (mut i32) (i32.const 7)))"#,
    )
    .unwrap();
    {
        let mut st = Store::new(engine.clone());
        let inst = Instance::new(&mut st, &zero_mod, &imports! {}).unwrap();
        let exec = WorldExecutor::from_single_instance(st, inst).unwrap();
        let slot0 = exec.checkpoint_slot(42u64).unwrap();
        for mode in [
            CheckpointCompression::None,
            CheckpointCompression::Lz4Fast,
            CheckpointCompression::Zlib,
        ] {
            let arch = slot0
                .save_checkpoint(&engine, mode, |v| Ok(v.to_le_bytes().to_vec()))
                .unwrap();
            assert_eq!(arch.header().used_pages.pages(), 0);
            assert_eq!(arch.header().non_zero_chunks, 0);
            let restored = WorldSlot::restore_checkpoint(&arch, &engine, None, |b| {
                Ok(u64::from_le_bytes(b.try_into().unwrap()))
            })
            .unwrap();
            assert_eq!(restored.used_pages().pages(), 0);
            assert_eq!(*restored.context(), 42u64);
        }
    }

    let pat_mod = Module::new(
        &store0,
        r#"
        (module
          (memory (export "memory") 4 8)
          (func (export "write_byte") (param $p i32) (param $b i32)
            (i32.store8 (local.get $p) (local.get $b))
          )
        )
        "#,
    )
    .unwrap();
    let mut st = Store::new(engine.clone());
    let inst = Instance::new(&mut st, &pat_mod, &imports! {}).unwrap();
    let mut exec = WorldExecutor::from_single_instance(st, inst).unwrap();
    {
        let (st_ref, main_inst, _, _, _) = exec.parts_mut();
        let wb = main_inst
            .exports
            .get_typed_function::<(i32, i32), ()>(&*st_ref, "write_byte")
            .unwrap();
        // Page 0..2 (128 KiB): periodic 3-byte overlapping RLE pattern + 1-byte run
        for i in 0..70_000i32 {
            let v = if i < 35_000 { (i % 3) * 73 + 11 } else { 0x5A };
            wb.call(st_ref, i, v).unwrap();
        }
        // Page 3 (64 KiB): incompressible xorshift64* high-entropy bytes
        let mut rng: u64 = 0x1234_5678_9ABC_DEF0;
        for i in 0..65_536i32 {
            rng ^= rng >> 12;
            rng ^= rng << 25;
            rng ^= rng >> 27;
            let byte = (rng.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 56) as i32;
            wb.call(st_ref, 3 * 65_536 + i, byte).unwrap();
        }
    }
    let slot = exec.checkpoint_slot(()).unwrap();
    for mode in [
        CheckpointCompression::None,
        CheckpointCompression::Lz4Fast,
        CheckpointCompression::Zlib,
    ] {
        let arch = slot
            .save_checkpoint(&engine, mode, |_| Ok(Vec::new()))
            .unwrap();
        let restored =
            WorldSlot::restore_checkpoint(&arch, &engine, None, |_| Ok(())).unwrap();
        assert_eq!(restored.memory().as_slice(), slot.memory().as_slice());
    }
}

#[test]
fn adversarial_chk19_corruption_truncation_version_engine_and_parent_mismatch_rejected() {
    let engine = make_local_cow_engine(16);
    let cstore = Store::new(engine.clone());
    let mod_v1 = Module::new(
        &cstore,
        r#"
        (module
          (memory (export "memory") 2 8)
          (global (export "g") (mut i32) (i32.const 10))
          (func (export "bump") (param $v i32)
            (i32.store (i32.const 0) (local.get $v))
            (global.set 0 (i32.add (global.get 0) (local.get $v)))
          )
        )
        "#,
    )
    .unwrap();

    let mut st = Store::new(engine.clone());
    let inst = Instance::new(&mut st, &mod_v1, &imports! {}).unwrap();
    let mut exec = WorldExecutor::from_single_instance(st, inst).unwrap();
    {
        let (s, m, _, _, _) = exec.parts_mut();
        m.exports
            .get_typed_function::<i32, ()>(&*s, "bump")
            .unwrap()
            .call(s, 0x1234)
            .unwrap();
    }
    let parent_slot = exec.checkpoint_slot(1u32).unwrap();
    {
        let (s, m, _, _, _) = exec.parts_mut();
        m.exports
            .get_typed_function::<i32, ()>(&*s, "bump")
            .unwrap()
            .call(s, 0x5678)
            .unwrap();
    }
    let child_slot = exec.checkpoint_slot(2u32).unwrap();

    let arch = parent_slot
        .save_checkpoint(&engine, CheckpointCompression::Lz4Fast, |v| {
            Ok(v.to_le_bytes().to_vec())
        })
        .unwrap();
    let delta = child_slot
        .diff_from_parent(&parent_slot, &engine, CheckpointCompression::Lz4Fast, |v| {
            Ok(v.to_le_bytes().to_vec())
        })
        .unwrap();

    let raw_arch = arch.as_bytes().to_vec();
    let raw_delta = delta.as_bytes().to_vec();

    // 1. Wrong magic cross-wire rejection
    assert!(WorldCheckpointArchive::from_bytes(raw_delta.clone()).is_err());
    assert!(IncrementalWorldDelta::from_bytes(raw_arch.clone()).is_err());
    assert_eq!(&raw_arch[0..8], &WORLD_CHECKPOINT_MAGIC);
    assert_eq!(&raw_delta[0..8], &WORLD_DELTA_MAGIC);

    // 2. Truncated buffers across headers, payloads, and trailing MACs
    for cut in [
        0usize,
        1,
        7,
        8,
        11,
        23,
        40,
        raw_arch.len() / 2,
        raw_arch.len() - 33,
        raw_arch.len() - 1,
    ] {
        assert!(
            WorldCheckpointArchive::from_bytes(raw_arch[..cut].to_vec()).is_err(),
            "truncated archive at {cut} bytes must return Err"
        );
    }
    for cut in [
        0usize,
        5,
        10,
        30,
        raw_delta.len() / 2,
        raw_delta.len() - 33,
        raw_delta.len() - 1,
    ] {
        assert!(
            IncrementalWorldDelta::from_bytes(raw_delta[..cut].to_vec()).is_err(),
            "truncated delta at {cut} bytes must return Err"
        );
    }

    // 3. Unsupported format version (`0`, `2`, `99`) and wrong endianness (`'B'`)
    for bad_ver in [0u16, 2, 99] {
        let mut b = raw_arch.clone();
        b[8..10].copy_from_slice(&bad_ver.to_le_bytes());
        let err = WorldCheckpointArchive::from_bytes(b).unwrap_err();
        assert!(err.contains("unsupported checkpoint format version"), "{err}");

        let mut d = raw_delta.clone();
        d[8..10].copy_from_slice(&bad_ver.to_le_bytes());
        let derr = IncrementalWorldDelta::from_bytes(d).unwrap_err();
        assert!(
            derr.contains("unsupported incremental delta format version"),
            "{derr}"
        );
    }
    {
        let mut b = raw_arch.clone();
        b[10] = b'B';
        let err = WorldCheckpointArchive::from_bytes(b).unwrap_err();
        assert!(err.contains("endianness"), "{err}");
    }

    // 4. Single bit-flip in header, compressed payload, and trailing BLAKE3 digest -> clean Err!
    for flip_pos in [
        11usize,
        16,
        32,
        raw_arch.len() / 2,
        raw_arch.len() - 40,
        raw_arch.len() - 1,
    ] {
        let mut corrupted = raw_arch.clone();
        corrupted[flip_pos] ^= 0x01;
        let err = WorldCheckpointArchive::from_bytes(corrupted).unwrap_err();
        assert!(
            err.contains("BLAKE3"),
            "bit flip at {flip_pos} must fail BLAKE3 verification, got: {err}"
        );
    }
    for flip_pos in [12usize, raw_delta.len() / 2, raw_delta.len() - 1] {
        let mut corrupted = raw_delta.clone();
        corrupted[flip_pos] ^= 0x80;
        let err = IncrementalWorldDelta::from_bytes(corrupted).unwrap_err();
        assert!(err.contains("BLAKE3"), "{err}");
    }

    // 5. Mismatched `Engine::deterministic_id()` rejection (e.g. Fuel-Metered vs Unmetered Cranelift,
    // and Singlepass vs Cranelift when both features are compiled in).
    #[cfg(feature = "cranelift")]
    {
        let mut cl_fuel = wasmer_engine::sys::Cranelift::default();
        cl_fuel.enable_fuel_metering(true);
        let fuel_engine = Engine::from(cl_fuel);
        assert_ne!(engine.deterministic_id(), fuel_engine.deterministic_id());

        let err = arch
            .restore(&fuel_engine, None, |b| {
                Ok(u32::from_le_bytes(b.try_into().unwrap()))
            })
            .unwrap_err();
        assert!(err.contains("checkpoint engine mismatch"), "{err}");

        let derr = delta
            .apply_to_parent(&parent_slot, &fuel_engine, None, |b| {
                Ok(u32::from_le_bytes(b.try_into().unwrap()))
            })
            .unwrap_err();
        assert!(derr.contains("incremental delta engine mismatch"), "{derr}");
    }
    #[cfg(all(feature = "cranelift", feature = "singlepass"))]
    {
        let sp_engine = Engine::from(wasmer_engine::sys::Singlepass::default());
        assert!(
            arch.restore(&sp_engine, None, |_| Ok(0u32))
                .unwrap_err()
                .contains("engine mismatch")
        );
    }

    // 6. Wrong parent `WorldSlot` (same `used_pages`, 1 mutated byte/global!) rejected on delta apply
    let err_wrong_parent = delta
        .apply_to_parent(&child_slot, &engine, None, |b| {
            Ok(u32::from_le_bytes(b.try_into().unwrap()))
        })
        .unwrap_err();
    assert!(
        err_wrong_parent.contains("parent digest mismatch"),
        "{err_wrong_parent}"
    );

    // Also test a brand-new un-hashed wrong parent slot (no cached digest yet!)
    let unhashed_wrong_parent = {
        let mut st2 = Store::new(engine.clone());
        let inst2 = Instance::new(&mut st2, &mod_v1, &imports! {}).unwrap();
        let exec2 = WorldExecutor::from_single_instance(st2, inst2).unwrap();
        exec2.checkpoint_slot(0u32).unwrap()
    };
    let err_unhashed = delta
        .apply_to_parent(&unhashed_wrong_parent, &engine, None, |_| Ok(0u32))
        .unwrap_err();
    assert!(err_unhashed.contains("parent digest mismatch"), "{err_unhashed}");

    // 7. Mounting a restored `WorldSlot` onto a mismatched module schema fails atomically with 0 mutation
    let mod_v2_extra_global = Module::new(
        &cstore,
        r#"
        (module
          (memory (export "memory") 2 8)
          (global (export "g") (mut i32) (i32.const 77))
          (global (export "g2") (mut i32) (i32.const 88))
          (func (export "bump") (param $v i32) (nop))
        )
        "#,
    )
    .unwrap();
    let restored_parent = arch
        .restore(&engine, None, |b| {
            Ok(u32::from_le_bytes(b.try_into().unwrap()))
        })
        .unwrap();
    let mut st_bad = Store::new(engine.clone());
    let inst_bad = Instance::new(&mut st_bad, &mod_v2_extra_global, &imports! {}).unwrap();
    let mut exec_bad = WorldExecutor::from_single_instance(st_bad, inst_bad).unwrap();
    assert!(exec_bad.mount_slot(&restored_parent).is_err());
    // Verify `exec_bad`'s global `g` remained untouched (`77`)!
    let g_handle = exec_bad
        .main_instance()
        .exports
        .get_global("g")
        .unwrap()
        .clone();
    let g_val = g_handle.get(exec_bad.store_mut());
    assert_eq!(g_val, Value::I32(77));
}
