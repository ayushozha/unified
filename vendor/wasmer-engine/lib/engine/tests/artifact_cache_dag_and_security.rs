#![cfg(all(feature = "sys", feature = "wat"))]

use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{Duration, SystemTime};

use wasmer_engine::sys::{BaseTunables, NativeEngineExt};
use wasmer_engine::{
    CheckpointCompression, CheckpointDagStore, ContentAddressedArtifactCache, CowMemoryBuffer,
    CowOverlayVfs, DAG_CHUNK_SIZE, EncryptedSnapshotEnvelope, Engine, EnvScrubAction, Instance,
    Memory, MemoryStyle, MemoryType, Module, Pages, PortableWorkerBundle, RestoreSanitizePolicy,
    Store, Table, TableType, TenantEncryptionKey, Type, Value, VfsBaseLayer, WASI_OFLAGS_CREAT,
    WASI_RIGHTS_FD_READ, WASI_RIGHTS_FD_WRITE, WorkerAbiDescriptor, WorldCheckpointArchive,
    WorldExecutor, WorldSlot, imports,
};

fn make_cow_engine(reservation_pages: u32) -> Engine {
    let mut engine = Engine::default();
    let tunables = BaseTunables::new()
        .with_memory_style(MemoryStyle::Dynamic {
            offset_guard_size: 0,
        })
        .with_cow_memory(Pages::try_from_pages(reservation_pages).unwrap());
    engine.set_tunables(tunables);
    engine
}

#[cfg(feature = "cranelift")]
fn make_fuel_cow_engine(reservation_pages: u32) -> Engine {
    let mut compiler = wasmer_compiler_cranelift::Cranelift::default();
    compiler.enable_fuel_metering(true);
    let mut engine = Engine::new(
        Box::new(compiler),
        Default::default(),
        wasmer_engine::sys::Features::default(),
    );
    let tunables = BaseTunables::new()
        .with_memory_style(MemoryStyle::Dynamic {
            offset_guard_size: 0,
        })
        .with_cow_memory(Pages::try_from_pages(reservation_pages).unwrap());
    engine.set_tunables(tunables);
    engine
}

#[test]
fn eng20_concurrent_16_thread_stampede_engine_key_isolation_self_heal_and_lru_eviction() {
    let dir = tempfile::tempdir().unwrap();
    let cache = ContentAddressedArtifactCache::open(dir.path(), None).unwrap();
    let engine = make_cow_engine(16);

    let wat = r#"
    (module
      (func (export "compute") (param i32) (result i32)
        (i32.add (i32.mul (local.get 0) (i32.const 7)) (i32.const 13))
      )
    )
    "#;
    let wasm_bytes = wat::parse_str(wat).unwrap();

    // 1. 16-thread concurrent stampede on a cold cache: zero half-written `.wasmu` races!
    let barrier = Arc::new(Barrier::new(16));
    let mut handles = Vec::with_capacity(16);
    for tid in 0..16i32 {
        let c = cache.clone();
        let eng = engine.clone();
        let wb = wasm_bytes.clone();
        let bar = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            let mut store = Store::new(eng);
            bar.wait();
            let (module, _hit) = c.get_or_compile(&store, &wb).unwrap();
            let inst = Instance::new(&mut store, &module, &imports! {}).unwrap();
            let f = inst
                .exports
                .get_typed_function::<i32, i32>(&store, "compute")
                .unwrap();
            assert_eq!(f.call(&mut store, tid).unwrap(), tid * 7 + 13);
        }));
    }
    for h in handles {
        h.join().unwrap();
    }

    let st1 = cache.stats().unwrap();
    assert_eq!(st1.artifact_count, 1);
    assert!(st1.total_bytes > 0);

    // Warm lookup must hit immediately.
    let store_warm = Store::new(engine.clone());
    let (_m_warm, was_hit) = cache.get_or_compile(&store_warm, &wasm_bytes).unwrap();
    assert!(was_hit, "warm lookup must be a cache hit");

    // 2. Engine deterministic_id isolation: fuel-metered engine must map to a distinct key!
    let key_base = cache.compute_key(&engine, &wasm_bytes);
    #[cfg(feature = "cranelift")]
    {
        let fuel_engine = make_fuel_cow_engine(16);
        let key_fuel = cache.compute_key(&fuel_engine, &wasm_bytes);
        assert_ne!(key_base, key_fuel);
    }

    // 3. Corrupted `.wasmu` file on disk self-heals on `get_or_compile` without panicking!
    let art_path = cache.artifact_path(key_base);
    std::fs::write(&art_path, b"CORRUPTED_NOT_A_MACHO_OR_ELF").unwrap();
    assert!(cache.get(&store_warm, &wasm_bytes).is_err());
    let (healed_mod, was_hit_after_corrupt) =
        cache.get_or_compile(&store_warm, &wasm_bytes).unwrap();
    assert!(!was_hit_after_corrupt);
    let mut store_verify = Store::new(engine.clone());
    let inst_v = Instance::new(&mut store_verify, &healed_mod, &imports! {}).unwrap();
    let fv = inst_v
        .exports
        .get_typed_function::<i32, i32>(&store_verify, "compute")
        .unwrap();
    assert_eq!(fv.call(&mut store_verify, 10).unwrap(), 83);

    // 4. Deterministic byte-budget LRU eviction: keep hot module #0 while evicting older entries.
    let lru_dir = tempfile::tempdir().unwrap();
    let sample_size = std::fs::metadata(&art_path).unwrap().len();
    // Budget holds at most 2 compiled modules (`2.5 * sample_size`).
    let budget = sample_size * 2 + sample_size / 2;
    let lru_cache = ContentAddressedArtifactCache::open(lru_dir.path(), Some(budget)).unwrap();

    let mut mod_wasms = Vec::with_capacity(5);
    for idx in 0..5 {
        let w = wat::parse_str(&format!(
            "(module (func (export \"f\") (result i32) (i32.const {})))",
            100 + idx
        ))
        .unwrap();
        let s = Store::new(engine.clone());
        let (_m, hit) = lru_cache.get_or_compile(&s, &w).unwrap();
        assert!(!hit);
        // Assign distinct ascending mtimes so LRU order is 100% deterministic without sleeping!
        let k = lru_cache.compute_key(&engine, &w);
        let p = lru_cache.artifact_path(k);
        if p.is_file()
            && let Ok(f) = std::fs::OpenOptions::new().write(true).open(&p)
        {
            let ts = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + (idx as u64) * 10);
            let _ = f.set_modified(ts);
        }
        mod_wasms.push(w);
    }
    let lru_stats = lru_cache.stats().unwrap();
    assert!(
        lru_stats.total_bytes <= budget,
        "LRU cache total_bytes ({}) exceeded budget ({budget})",
        lru_stats.total_bytes
    );
    assert!(lru_stats.artifact_count <= 2);
    // Oldest module #0 must have been evicted while newest module #4 remains cached!
    let s_check = Store::new(engine.clone());
    assert!(lru_cache.get(&s_check, &mod_wasms[0]).unwrap().is_none());
    assert!(lru_cache.get(&s_check, &mod_wasms[4]).unwrap().is_some());
}

#[test]
fn chk23_multi_level_37_node_branching_dag_deduplication_and_gc_pack_compaction() {
    let engine = make_cow_engine(128);
    // 64 Wasm pages = 4 MiB committed linear memory (`256` x `16 KiB` chunks).
    let wat = r#"
    (module
      (memory (export "memory") 64 128)
      (global $turn (export "turn") (mut i32) (i32.const 0))
      (func (export "seed_root")
        ;; Populate 192 non-zero 16 KiB chunks (3 MiB of shared structured payload)
        (local $i i32)
        (local.set $i (i32.const 0))
        (block $done
          (loop $lp
            (br_if $done (i32.ge_u (local.get $i) (i32.const 192)))
            (i32.store
              (i32.mul (local.get $i) (i32.const 4096))
              (i32.add (i32.const 0x5A0000) (local.get $i)))
            (i32.store
              (i32.add (i32.mul (local.get $i) (i32.const 4096)) (i32.const 2048))
              (i32.mul (local.get $i) (i32.const 97)))
            (local.set $i (i32.add (local.get $i) (i32.const 1)))
            (br $lp)
          )
        )
      )
      (func (export "mutate_branch") (param $chunk_idx i32) (param $val i32)
        (i32.store
          (i32.mul (local.get $chunk_idx) (i32.const 4096))
          (local.get $val))
        (global.set $turn (i32.add (global.get $turn) (i32.const 1)))
      )
      (func (export "read_chunk_head") (param $chunk_idx i32) (result i32)
        (i32.load (i32.mul (local.get $chunk_idx) (i32.const 4096)))
      )
    )
    "#;

    let cstore = Store::new(engine.clone());
    let module = Module::new(&cstore, wat).unwrap();
    let mut store = Store::new(engine.clone());
    let inst = Instance::new(&mut store, &module, &imports! {}).unwrap();
    let mut exec = WorldExecutor::from_single_instance(store, inst).unwrap();

    {
        let f_seed = exec
            .main_instance()
            .exports
            .get_typed_function::<(), ()>(exec.store(), "seed_root")
            .unwrap();
        f_seed.call(exec.store_mut()).unwrap();
    }
    let root_slot: WorldSlot<Vec<u8>> = exec.checkpoint_slot(b"ctx_root".to_vec()).unwrap();

    let dag_dir = tempfile::tempdir().unwrap();
    let dag = CheckpointDagStore::open(dag_dir.path()).unwrap();
    let root_id = dag
        .put_slot(&root_slot, &engine, Vec::new(), |c| Ok(c.clone()))
        .unwrap();

    // Depth 1: 4 branches off `root_slot`, each dirtying only 1 `16 KiB` chunk!
    let mut depth1_slots = Vec::with_capacity(4);
    let mut depth1_ids = Vec::with_capacity(4);
    for d1 in 0..4i32 {
        exec.mount_slot(&root_slot).unwrap();
        let f_mut = exec
            .main_instance()
            .exports
            .get_typed_function::<(i32, i32), ()>(exec.store(), "mutate_branch")
            .unwrap();
        f_mut.call(exec.store_mut(), 10 + d1, 10_000 + d1).unwrap();
        let s1 = exec
            .checkpoint_slot(format!("ctx_d1_{d1}").into_bytes())
            .unwrap();
        let id1 = dag
            .put_slot(&s1, &engine, vec![root_id], |c| Ok(c.clone()))
            .unwrap();
        depth1_slots.push(s1);
        depth1_ids.push(id1);
    }

    // Depth 2: 32 leaf worlds (8 per depth-1 parent), each dirtying 1 leaf `16 KiB` chunk!
    let mut leaf_ids = Vec::with_capacity(32);
    for (d1_idx, (p_slot, &p_id)) in depth1_slots.iter().zip(depth1_ids.iter()).enumerate() {
        for k in 0..8i32 {
            let leaf_num = (d1_idx as i32) * 8 + k;
            exec.mount_slot(p_slot).unwrap();
            let f_mut = exec
                .main_instance()
                .exports
                .get_typed_function::<(i32, i32), ()>(exec.store(), "mutate_branch")
                .unwrap();
            f_mut
                .call(exec.store_mut(), 50 + leaf_num, 900_000 + leaf_num)
                .unwrap();
            let s_leaf = exec
                .checkpoint_slot(format!("ctx_leaf_{leaf_num}").into_bytes())
                .unwrap();
            let lid = dag
                .put_slot(&s_leaf, &engine, vec![p_id], |c| Ok(c.clone()))
                .unwrap();
            leaf_ids.push((leaf_num, d1_idx as i32, lid));
        }
    }

    let stats_37 = dag.stats().unwrap();
    assert_eq!(stats_37.node_count, 37); // 1 root + 4 depth-1 + 32 leaves
    // Total unique 4 KiB data chunks + deduplicated L1 page-directory buckets + ctx chunks:
    // Without deduplication: 37 * 192 = 7,104 memory chunks + 37 manifests.
    assert!(
        stats_37.unique_chunk_count >= 192 + 4 + 32 && stats_37.unique_chunk_count <= 320,
        "unexpected unique_chunk_count={}",
        stats_37.unique_chunk_count
    );
    assert!(
        stats_37.total_disk_bytes < 512 * 1024,
        "expected strong chunk+LZ4 deduplication (<512 KiB), got {} B",
        stats_37.total_disk_bytes
    );

    // Restore leaf #27 (`d1 = 3, k = 3`) onto a brand-new Store & verify exact ancestry mutations!
    let (_, expected_d1, leaf27_id) = leaf_ids[27];
    let restored_27: WorldSlot<Vec<u8>> = dag
        .restore_slot(&leaf27_id, &engine, None, |b| Ok(b.to_vec()))
        .unwrap();
    assert_eq!(restored_27.context(), b"ctx_leaf_27");
    let mut fresh_store = Store::new(engine.clone());
    let fresh_inst = Instance::new(&mut fresh_store, &module, &imports! {}).unwrap();
    let mut fresh_exec = WorldExecutor::from_single_instance(fresh_store, fresh_inst).unwrap();
    fresh_exec.mount_slot(&restored_27).unwrap();
    let f_read = fresh_exec
        .main_instance()
        .exports
        .get_typed_function::<i32, i32>(fresh_exec.store(), "read_chunk_head")
        .unwrap();
    assert_eq!(
        f_read.call(fresh_exec.store_mut(), 10 + expected_d1).unwrap(),
        10_000 + expected_d1
    );
    assert_eq!(f_read.call(fresh_exec.store_mut(), 50 + 27).unwrap(), 900_027);
    assert_eq!(f_read.call(fresh_exec.store_mut(), 0).unwrap(), 0x5A0000);

    // Garbage-collect all branches except leaf #27 and its transitive ancestors (`leaf27 -> d1_3 -> root` = 3 nodes)!
    let gc_stats = dag.gc_retain_roots(&[leaf27_id], true).unwrap();
    assert_eq!(gc_stats.deleted_nodes, 34);
    assert!(gc_stats.reclaimed_chunks >= 31 + 3); // 31 pruned leaves + 3 pruned depth-1 chunks + their ctx blobs
    assert!(gc_stats.reclaimed_disk_bytes > 0);
    assert!(dag.get_manifest(&leaf_ids[0].2).is_err());

    // Retained `leaf27` and `root_id` MUST still restore bit-identically after pack compaction!
    let post_gc_27: WorldSlot<Vec<u8>> = dag
        .restore_slot(&leaf27_id, &engine, None, |b| Ok(b.to_vec()))
        .unwrap();
    assert_eq!(post_gc_27.memory().as_slice(), restored_27.memory().as_slice());
    let _ = DAG_CHUNK_SIZE;
}

#[test]
fn chk16_portable_worker_bundle_multi_instance_transfer_and_abi_mismatch_rejection() {
    let engine = make_cow_engine(32);

    let main_wat = r#"
    (module
      (import "env" "memory" (memory 4 32))
      (import "env" "__indirect_function_table" (table 4 funcref))
      (type $sig (func (param i32) (result i32)))
      (global $bias (mut i32) (i32.const 100))
      (func (export "set_bias") (param i32) (global.set $bias (local.get 0)))
      (func (export "eval_via_side") (param i32) (result i32)
        (i32.add
          (global.get $bias)
          (call_indirect (type $sig) (local.get 0) (i32.const 2)))
      )
    )
    "#;
    let side_wat = r#"
    (module
      (import "env" "memory" (memory 4 32))
      (import "env" "__indirect_function_table" (table 4 funcref))
      (global $factor (mut i32) (i32.const 5))
      (func $mul_fn (export "mul_fn") (param i32) (result i32)
        (i32.mul (local.get 0) (global.get $factor))
      )
      (func (export "set_factor") (param i32) (global.set $factor (local.get 0)))
      (elem (i32.const 2) $mul_fn)
    )
    "#;
    let main_wasm = wat::parse_str(main_wat).unwrap();
    let side_wasm = wat::parse_str(side_wat).unwrap();
    let mod_hashes = vec![
        *blake3::hash(&main_wasm).as_bytes(),
        *blake3::hash(&side_wasm).as_bytes(),
    ];

    // Node A: instantiate `[main, side]`, mutate globals + memory, commit to DAG, and export `.wbnd`!
    let mut store_a = Store::new(engine.clone());
    let mod_main_a = Module::new(&store_a, &main_wasm).unwrap();
    let mod_side_a = Module::new(&store_a, &side_wasm).unwrap();
    let (mem_a, _) = Memory::new_cow(
        &mut store_a,
        MemoryType::new(Pages::try_from_pages(4).unwrap(), Some(Pages::try_from_pages(32).unwrap()), false).unwrap(),
        Pages::try_from_pages(32).unwrap(),
    )
    .unwrap();
    let tbl_a = Table::new(
        &mut store_a,
        TableType::new(Type::FuncRef, 4, None),
        Value::FuncRef(None),
    )
    .unwrap();
    let shared_a = imports! {
        "env" => {
            "memory" => mem_a.clone(),
            "__indirect_function_table" => tbl_a.clone(),
        }
    };
    let inst_main_a = Instance::new(&mut store_a, &mod_main_a, &shared_a).unwrap();
    let inst_side_a = Instance::new(&mut store_a, &mod_side_a, &shared_a).unwrap();
    inst_main_a
        .exports
        .get_typed_function::<i32, ()>(&store_a, "set_bias")
        .unwrap()
        .call(&mut store_a, 250)
        .unwrap();
    inst_side_a
        .exports
        .get_typed_function::<i32, ()>(&store_a, "set_factor")
        .unwrap()
        .call(&mut store_a, 9)
        .unwrap();

    let exec_a = WorldExecutor::new(store_a, mem_a, inst_main_a, vec![inst_side_a], vec![tbl_a]).unwrap();
    let slot_a = exec_a.checkpoint_slot(b"worker_a_state".to_vec()).unwrap();

    let node_a_dir = tempfile::tempdir().unwrap();
    let dag_a = CheckpointDagStore::open(node_a_dir.path()).unwrap();
    let nid = dag_a
        .put_slot(&slot_a, &engine, Vec::new(), |c| Ok(c.clone()))
        .unwrap();
    let abi_desc = WorkerAbiDescriptor::for_engine(&engine, mod_hashes.clone());
    let bundle = dag_a.export_portable_bundle(&nid, abi_desc).unwrap();
    let wire_bytes = bundle.to_bytes().unwrap();

    // Node B (completely separate DAG store + fresh Store): parse `.wbnd`, import, restore, execute!
    let parsed_bundle = PortableWorkerBundle::from_bytes(&wire_bytes).unwrap();
    let node_b_dir = tempfile::tempdir().unwrap();
    let dag_b = CheckpointDagStore::open(node_b_dir.path()).unwrap();
    let imported_id = dag_b
        .import_portable_bundle(&parsed_bundle, &engine, Some(&mod_hashes))
        .unwrap();
    assert_eq!(imported_id, nid);

    let slot_b: WorldSlot<Vec<u8>> = dag_b
        .restore_slot(&imported_id, &engine, None, |b| Ok(b.to_vec()))
        .unwrap();
    assert_eq!(slot_b.context(), b"worker_a_state");

    let mut store_b = Store::new(engine.clone());
    let mod_main_b = Module::new(&store_b, &main_wasm).unwrap();
    let mod_side_b = Module::new(&store_b, &side_wasm).unwrap();
    let (mem_b, _) = Memory::new_cow(
        &mut store_b,
        MemoryType::new(Pages::try_from_pages(4).unwrap(), Some(Pages::try_from_pages(32).unwrap()), false).unwrap(),
        Pages::try_from_pages(32).unwrap(),
    )
    .unwrap();
    let tbl_b = Table::new(
        &mut store_b,
        TableType::new(Type::FuncRef, 4, None),
        Value::FuncRef(None),
    )
    .unwrap();
    let shared_b = imports! {
        "env" => {
            "memory" => mem_b.clone(),
            "__indirect_function_table" => tbl_b.clone(),
        }
    };
    let inst_main_b = Instance::new(&mut store_b, &mod_main_b, &shared_b).unwrap();
    let inst_side_b = Instance::new(&mut store_b, &mod_side_b, &shared_b).unwrap();
    let mut exec_b =
        WorldExecutor::new(store_b, mem_b, inst_main_b, vec![inst_side_b], vec![tbl_b]).unwrap();
    exec_b.mount_slot(&slot_b).unwrap();
    let f_eval = exec_b
        .main_instance()
        .exports
        .get_typed_function::<i32, i32>(exec_b.store(), "eval_via_side")
        .unwrap();
    // 250 + (7 * 9) = 313!
    assert_eq!(f_eval.call(exec_b.store_mut(), 7).unwrap(), 313);

    // Adversarial CHK-16 rejections:
    // (a) Wrong module hash on destination worker
    let wrong_hashes = vec![[0xFFu8; 32], mod_hashes[1]];
    assert!(
        parsed_bundle
            .validate_compatibility(&engine, Some(&wrong_hashes))
            .is_err()
    );
    // (b) Incompatible Engine::deterministic_id (fuel-enabled engine)
    #[cfg(feature = "cranelift")]
    {
        let fuel_eng = make_fuel_cow_engine(32);
        assert!(
            parsed_bundle
                .validate_compatibility(&fuel_eng, Some(&mod_hashes))
                .is_err()
        );
    }
    // (c) Incompatible CPU arch / endianness on WorkerAbiDescriptor
    let mut bad_arch = parsed_bundle.abi().clone();
    bad_arch.cpu_arch = "riscv64".to_string();
    assert!(bad_arch.validate_on_worker(&engine, None).is_err());
    let mut bad_end = parsed_bundle.abi().clone();
    bad_end.endianness = b'B';
    assert!(bad_end.validate_on_worker(&engine, None).is_err());
    // (d) Tampered bundle wire byte
    let mut tampered = wire_bytes.clone();
    tampered[20] ^= 0x01;
    assert!(PortableWorkerBundle::from_bytes(&tampered).is_err());
}

#[test]
fn chk26_restore_sanitize_policy_scrubs_env_tokens_open_secret_files_and_ephemeral_sockets() {
    let base = VfsBaseLayer::empty();
    let mut vfs = CowOverlayVfs::new(base);
    let rw = WASI_RIGHTS_FD_READ | WASI_RIGHTS_FD_WRITE;

    // 1. Create normal persistent database file + keep open FD
    let db_fd = vfs
        .path_open(3, "/world/corp.db", WASI_OFLAGS_CREAT, rw, rw, 0, false, 1)
        .unwrap();
    vfs.fd_write_bytes(db_fd, b"SQLITE_SAFE_PAYLOAD", 2).unwrap();

    // 2. Create secret `.env` file AND an open+unlinked secret token file (classic leak vector!)
    let env_fd = vfs
        .path_open(3, "/world/.env", WASI_OFLAGS_CREAT, rw, rw, 0, false, 3)
        .unwrap();
    vfs.fd_write_bytes(env_fd, b"STRIPE_LIVE_SECRET=sk_live_999888777", 4)
        .unwrap();
    vfs.fd_close(env_fd).unwrap();

    vfs.path_create_directory(3, "/run", 5).unwrap();
    vfs.path_create_directory(3, "/run/secrets", 6).unwrap();
    let open_sec_fd = vfs
        .path_open(
            3,
            "/run/secrets/lease.secret_token",
            WASI_OFLAGS_CREAT,
            rw,
            rw,
            0,
            false,
            7,
        )
        .unwrap();
    vfs.fd_write_bytes(open_sec_fd, b"BEARER_TOP_SECRET_OAUTH_LEASE", 8)
        .unwrap();
    // Unlink while keeping `open_sec_fd` open to prove CHK-26 STILL purges the open anonymous inode!
    vfs.path_unlink_file(3, "/run/secrets/lease.secret_token")
        .unwrap();

    // 3. Open two ephemeral socket/lease FDs and mark them ephemeral (`CHK-26`)
    let sock_fd_1 = vfs
        .path_open(3, "/tmp/ephemeral_sock_1", WASI_OFLAGS_CREAT, rw, rw, 0, false, 9)
        .unwrap();
    let sock_fd_2 = vfs
        .path_open(3, "/tmp/ephemeral_sock_2", WASI_OFLAGS_CREAT, rw, rw, 0, false, 10)
        .unwrap();
    vfs.mark_fd_ephemeral(sock_fd_1, true).unwrap();
    vfs.mark_fd_ephemeral(sock_fd_2, true).unwrap();
    assert!(vfs.fd_is_ephemeral(sock_fd_1).unwrap());

    let mut env_vars = vec![
        b"PATH=/usr/local/bin:/usr/bin".to_vec(),
        b"OPENAI_API_KEY=sk-proj-ULTRA-SECRET-12345".to_vec(),
        b"AWS_SESSION_TOKEN=FwoGZXIvYXdzEBYaDH_SECRET".to_vec(),
        b"PYTHONHASHSEED=0".to_vec(),
        b"Authorization=Bearer secret_jwt_xyz".to_vec(),
    ];

    let policy = RestoreSanitizePolicy::strict_defaults();
    let report = policy.sanitize_vfs_and_env(&mut vfs, &mut env_vars);
    assert_eq!(report.scrubbed_env_vars, 3);
    assert_eq!(report.scrubbed_vfs_files, 2); // `/world/.env` + open unlinked `/run/secrets/lease.secret_token`
    assert_eq!(report.closed_ephemeral_fds, 2);

    // Verify open secret FD and ephemeral socket FDs are closed, while `db_fd` remains alive!
    assert!(vfs.fd_filestat_get(open_sec_fd, 20).is_err());
    assert!(vfs.fd_filestat_get(sock_fd_1, 20).is_err());
    assert!(vfs.fd_filestat_get(sock_fd_2, 20).is_err());
    assert_eq!(
        &*vfs.get_file("/world/corp.db").unwrap(),
        b"SQLITE_SAFE_PAYLOAD"
    );
    assert!(vfs.get_file("/world/.env").is_none());

    // Verify serialized `COWVFS01` wire bytes contain ZERO bytes of any scrubbed secret!
    let encoded_vfs = vfs.encode().unwrap();
    let vfs_lossy = String::from_utf8_lossy(&encoded_vfs);
    assert!(!vfs_lossy.contains("sk_live_999888777"));
    assert!(!vfs_lossy.contains("BEARER_TOP_SECRET_OAUTH_LEASE"));
    assert_eq!(
        env_vars,
        vec![
            b"PATH=/usr/local/bin:/usr/bin".to_vec(),
            b"PYTHONHASHSEED=0".to_vec(),
        ]
    );

    // Also verify `RedactPlaceholder` mode:
    let mut env_redact = vec![b"GITHUB_TOKEN=ghp_secret999".to_vec()];
    let p_redact = RestoreSanitizePolicy::strict_defaults()
        .with_env_action(EnvScrubAction::RedactPlaceholder("<SCRUBBED>".to_string()));
    assert_eq!(p_redact.sanitize_env_vars(&mut env_redact), 1);
    assert_eq!(env_redact, vec![b"GITHUB_TOKEN=<SCRUBBED>".to_vec()]);
}

#[test]
fn sec14_per_tenant_aead_encryption_protects_wchk_and_dag_and_rejects_tampering() {
    let engine = make_cow_engine(16);
    let wat = r#"
    (module
      (memory (export "memory") 2 16)
      (global $bal (export "bal") (mut i64) (i64.const 500000))
      (data (i32.const 64) "CONFIDENTIAL_TENANT_ALPHA_PORTFOLIO_POSITIONS_2026")
      (func (export "add_bal") (param i64) (result i64)
        (global.set $bal (i64.add (global.get $bal) (local.get 0)))
        (global.get $bal)
      )
    )
    "#;
    let cstore = Store::new(engine.clone());
    let module = Module::new(&cstore, wat).unwrap();
    let mut store = Store::new(engine.clone());
    let inst = Instance::new(&mut store, &module, &imports! {}).unwrap();
    let exec = WorldExecutor::from_single_instance(store, inst).unwrap();
    let slot = exec
        .checkpoint_slot(b"TENANT_ALPHA_VFS_SECRET_LEDGER".to_vec())
        .unwrap();

    let key_alpha = TenantEncryptionKey::derive("tenant-alpha", b"master-hsm-ikm-alpha-2026");
    let key_beta = TenantEncryptionKey::derive("tenant-beta", b"master-hsm-ikm-beta-2026");
    assert!(format!("{key_alpha:?}").contains("REDACTED"));

    // 1. Encrypted `.wchk` archive (`CheckpointCompression::None` so plaintext would be visible if unencrypted!)
    let arch =
        WorldCheckpointArchive::capture(&slot, &engine, CheckpointCompression::None, |c| {
            Ok(c.clone())
        })
        .unwrap();
    let aad = b"env=prod;region=us-west";
    let enc_bytes = arch
        .to_encrypted_bytes(&key_alpha, "tenant-alpha", aad)
        .unwrap();

    // Ciphertext MUST NOT contain confidential plaintext strings!
    let ct_lossy = String::from_utf8_lossy(&enc_bytes);
    assert!(!ct_lossy.contains("CONFIDENTIAL_TENANT_ALPHA_PORTFOLIO"));
    assert!(!ct_lossy.contains("TENANT_ALPHA_VFS_SECRET_LEDGER"));

    // Fresh nonce on every encryption call (semantic security / IND-CPA):
    let enc_bytes_2 = arch
        .to_encrypted_bytes(&key_alpha, "tenant-alpha", aad)
        .unwrap();
    assert_ne!(enc_bytes, enc_bytes_2);

    // Valid tenant key + tenant_id + AAD decrypts and restores bit-identically:
    let dec_arch =
        WorldCheckpointArchive::from_encrypted_bytes(&enc_bytes, &key_alpha, "tenant-alpha", aad)
            .unwrap();
    let restored = dec_arch
        .restore(&engine, None, |b| Ok(b.to_vec()))
        .unwrap();
    assert_eq!(restored.memory().as_slice(), slot.memory().as_slice());
    assert_eq!(restored.context(), slot.context());

    // Adversarial rejections (all verified in constant time BEFORE decompression):
    // (a) Wrong tenant key (`key_beta`)
    assert!(
        WorldCheckpointArchive::from_encrypted_bytes(&enc_bytes, &key_beta, "tenant-alpha", aad)
            .is_err()
    );
    // (b) Wrong expected `tenant_id` even with `key_alpha`
    assert!(
        WorldCheckpointArchive::from_encrypted_bytes(&enc_bytes, &key_alpha, "tenant-beta", aad)
            .is_err()
    );
    // (c) Wrong AAD
    assert!(
        WorldCheckpointArchive::from_encrypted_bytes(
            &enc_bytes,
            &key_alpha,
            "tenant-alpha",
            b"env=staging"
        )
        .is_err()
    );
    // (d) Single bit-flip in header, nonce, ciphertext, and trailing MAC tag
    for flip_idx in [10usize, 25, enc_bytes.len() / 2, enc_bytes.len() - 1] {
        let mut bad = enc_bytes.clone();
        bad[flip_idx] ^= 0x80;
        assert!(
            EncryptedSnapshotEnvelope::decrypt(&bad, &key_alpha, "tenant-alpha", aad).is_err(),
            "bit-flip at offset {flip_idx} must fail MAC verification"
        );
    }

    // 2. Encrypted `CheckpointDagStore`: packs & manifests on disk contain zero cleartext!
    let enc_dag_dir = tempfile::tempdir().unwrap();
    let enc_dag =
        CheckpointDagStore::open_encrypted(enc_dag_dir.path(), key_alpha.clone(), "tenant-alpha")
            .unwrap();
    let nid = enc_dag
        .put_slot(&slot, &engine, Vec::new(), |c| Ok(c.clone()))
        .unwrap();

    // Opening the same DAG directory with `key_beta` MUST fail to read packs/manifests!
    assert!(
        CheckpointDagStore::open_encrypted(enc_dag_dir.path(), key_beta, "tenant-alpha").is_err()
    );
    let dag_restored: WorldSlot<Vec<u8>> = enc_dag
        .restore_slot(&nid, &engine, None, |b| Ok(b.to_vec()))
        .unwrap();
    assert_eq!(dag_restored.memory().as_slice(), slot.memory().as_slice());
}

#[test]
fn sec23_zero_data_retention_volatile_scrubs_cow_memory_and_vfs_buffers_without_guard_fault() {
    let mem_scrub_before = CowMemoryBuffer::total_zdr_scrubbed_bytes();
    let vfs_scrub_before = CowOverlayVfs::total_zdr_scrubbed_bytes();

    // 1. Allocate a buffer with 4 committed pages (256 KiB) and 16 reservation pages + 64 KiB guard
    // so `[256 KiB .. 1088 KiB)` is `PROT_NONE` (proving ZDR never faults uncommitted/guard pages!).
    let mut buf = CowMemoryBuffer::allocate_with_guard(
        Pages::try_from_pages(16).unwrap(),
        Pages::try_from_pages(4).unwrap(),
        65_536,
    )
    .unwrap();
    buf.set_zero_on_drop(true);
    assert!(buf.zero_on_drop());
    buf.write_bytes(0, &[0xCC; 131_072]).unwrap();
    buf.write_bytes(131_072, b"HIPAA_PHI_RECORD_SSN_000_00_0000").unwrap();

    // Fork a CoW child (inherits `zero_on_drop = true`); manually scrub parent and verify child is untouched!
    let child_fork = buf.fork_cow().unwrap();
    assert!(child_fork.zero_on_drop());
    let manual_scrubbed = buf.scrub_committed_bytes();
    assert_eq!(manual_scrubbed, 4 * 65_536);
    assert!(buf.as_slice().iter().all(|&b| b == 0));
    assert_eq!(&child_fork.as_slice()[0..8], &[0xCC; 8]);

    // Prevent double-counting on `buf` drop, then drop `child_fork` to verify `Drop` auto-scrubs 256 KiB!
    buf.set_zero_on_drop(false);
    drop(buf);
    let after_manual = CowMemoryBuffer::total_zdr_scrubbed_bytes();
    assert!(after_manual >= mem_scrub_before + 262_144);

    drop(child_fork);
    let after_drop = CowMemoryBuffer::total_zdr_scrubbed_bytes();
    assert!(after_drop >= after_manual + 262_144);

    // 2. Verify `CowOverlayVfs` `zero_on_drop` scrubs uniquely owned files & stdio buffers on unlink/drop!
    let mut vfs = CowOverlayVfs::new(VfsBaseLayer::empty());
    vfs.set_zero_on_drop(true);
    assert!(vfs.zero_on_drop());
    let rw = WASI_RIGHTS_FD_READ | WASI_RIGHTS_FD_WRITE;
    let fd = vfs
        .path_open(3, "/world/patient.phi", WASI_OFLAGS_CREAT, rw, rw, 0, false, 1)
        .unwrap();
    vfs.fd_write_bytes(fd, &[0x77; 8_192], 2).unwrap();
    vfs.fd_write_bytes(1, b"STDOUT_SENSITIVE_TRACE", 3).unwrap();
    vfs.fd_close(fd).unwrap();
    drop(vfs);

    let vfs_scrub_after = CowOverlayVfs::total_zdr_scrubbed_bytes();
    assert!(
        vfs_scrub_after >= vfs_scrub_before + 8_192 + 22,
        "expected >= 8,214 VFS bytes scrubbed on ZDR drop, delta = {}",
        vfs_scrub_after - vfs_scrub_before
    );
}
