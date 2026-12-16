#![cfg(all(feature = "sys", feature = "wat"))]

use std::sync::Arc;

use wasmer_engine::sys::{BaseTunables, NativeEngineExt};
use wasmer_engine::{
    CheckpointCompression, CowOverlayVfs, Engine, Instance, MemoryStyle, Module, Pages, Store,
    Value, VfsAccessMode, VfsAdvisoryLock, VfsBaseLayer, VfsResourceQuota, WASI_EBADF, WASI_EEXIST,
    WASI_EFBIG, WASI_EISDIR, WASI_EMFILE, WASI_ENOENT, WASI_ENOSPC, WASI_ENOTEMPTY,
    WASI_FDFLAGS_APPEND, WASI_FDFLAGS_NONBLOCK, WASI_OFLAGS_CREAT, WASI_OFLAGS_DIRECTORY,
    WASI_OFLAGS_EXCL, WASI_OFLAGS_TRUNC, WASI_RIGHTS_FD_READ, WASI_RIGHTS_FD_WRITE, WorldExecutor,
    WorldSlot, imports,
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

fn build_single_slot<C>(engine: &Engine, wat: &str, ctx: C) -> (Module, WorldExecutor, WorldSlot<C>)
where
    C: Clone,
{
    let cstore = Store::new(engine.clone());
    let module = Module::new(&cstore, wat).unwrap();
    let mut store = Store::new(engine.clone());
    let instance = Instance::new(&mut store, &module, &imports! {}).unwrap();
    let exec = WorldExecutor::from_single_instance(store, instance).unwrap();
    let slot = exec.checkpoint_slot(ctx).unwrap();
    (module, exec, slot)
}

#[test]
fn chk06_dup_shared_offsets_pread_pwrite_and_renumber_survive_fork_and_wchk_persistence() {
    let engine = make_cow_engine(8);
    let base = VfsBaseLayer::empty();
    let mut vfs = CowOverlayVfs::new(Arc::clone(&base));

    let rw_rights = WASI_RIGHTS_FD_READ | WASI_RIGHTS_FD_WRITE;
    let fd_a = vfs
        .path_open(
            3,
            "/world/wal_log.bin",
            WASI_OFLAGS_CREAT | WASI_OFLAGS_EXCL,
            rw_rights,
            rw_rights,
            0,
            false,
            1_000,
        )
        .unwrap();
    assert_eq!(fd_a, 4);
    assert_eq!(vfs.fd_write_bytes(fd_a, b"0123456789ABCDEF", 1_001).unwrap(), 16);
    assert_eq!(vfs.fd_tell(fd_a).unwrap(), 16);

    // Duplicate `fd_a` via both `fd_dup` (`fd_b == 5`) and `fd_dup_min` (`fd_c == 40`, cloexec=true).
    let fd_b = vfs.fd_dup(fd_a).unwrap();
    assert_eq!(fd_b, 5);
    let fd_c = vfs.fd_dup_min(fd_a, 40, true).unwrap();
    assert_eq!(fd_c, 40);
    assert!(vfs.fd_cloexec_get(fd_c).unwrap());
    assert!(!vfs.fd_cloexec_get(fd_b).unwrap());

    // Seeking on `fd_a` must update the shared open-file-description offset observed by `fd_b` and `fd_c`!
    assert_eq!(vfs.fd_seek(fd_a, 4, 0).unwrap(), 4);
    assert_eq!(vfs.fd_tell(fd_b).unwrap(), 4);
    assert_eq!(vfs.fd_tell(fd_c).unwrap(), 4);

    // Positional `fd_pwrite` and `fd_pread` must NOT modify the shared offset!
    assert_eq!(vfs.fd_pwrite_bytes(fd_b, 0, b"HEAD", 1_002).unwrap(), 4);
    assert_eq!(vfs.fd_tell(fd_a).unwrap(), 4);
    assert_eq!(vfs.fd_pread_bytes(fd_c, 0, 8).unwrap(), b"HEAD4567");
    assert_eq!(vfs.fd_tell(fd_c).unwrap(), 4);

    // Sequential read on `fd_b` advances shared offset `4 -> 10` across all three descriptors!
    assert_eq!(vfs.fd_read_bytes(fd_b, 6).unwrap(), b"456789");
    assert_eq!(vfs.fd_tell(fd_a).unwrap(), 10);
    assert_eq!(vfs.fd_tell(fd_c).unwrap(), 10);

    // Per-world advisory lock is shared on the underlying OpenFileDescription.
    vfs.fd_set_advisory_lock(fd_a, VfsAdvisoryLock::Exclusive)
        .unwrap();
    assert_eq!(
        vfs.fd_get_advisory_lock(fd_c).unwrap(),
        VfsAdvisoryLock::Exclusive
    );

    // Wrap in a `WorldSlot<CowOverlayVfs>`, fork CoW, persist to `.wchk`, restore in fresh Engine,
    // and verify shared-offset `dup` aliasing STILL holds after disk deserialization!
    let (_mod, _exec, parent_slot) = build_single_slot(
        &engine,
        r#"(module (memory (export "memory") 1 4) (global (mut i32) (i32.const 1)))"#,
        vfs,
    );
    let mut branch_slot = parent_slot.fork_cow().unwrap();
    assert_eq!(branch_slot.context_mut().fd_seek(fd_c, 2, 0).unwrap(), 2);
    // Parent offset must remain untouched at 10!
    assert_eq!(parent_slot.context().fd_tell(fd_a).unwrap(), 10);
    assert_eq!(branch_slot.context().fd_tell(fd_a).unwrap(), 2);

    let arch = branch_slot
        .save_checkpoint(&engine, CheckpointCompression::Lz4Fast, |v| v.encode())
        .unwrap();
    let fresh_engine = make_cow_engine(8);
    let base_for_decode = Arc::clone(&base);
    let mut restored_slot =
        WorldSlot::restore_checkpoint(&arch, &fresh_engine, None, move |bytes| {
            CowOverlayVfs::decode(base_for_decode, bytes)
        })
        .unwrap();

    // Seeking `fd_a` on the disk-restored world must STILL advance `fd_b` and `fd_c` together!
    assert_eq!(restored_slot.context().fd_tell(fd_b).unwrap(), 2);
    assert_eq!(
        restored_slot.context_mut().fd_write_bytes(fd_a, b"XY", 2_000).unwrap(),
        2
    );
    assert_eq!(restored_slot.context().fd_tell(fd_b).unwrap(), 4);
    assert_eq!(restored_slot.context().fd_tell(fd_c).unwrap(), 4);
    assert_eq!(
        restored_slot.context().fd_pread_bytes(fd_c, 0, 6).unwrap(),
        b"HEXY45"
    );
    assert_eq!(
        restored_slot.context().fd_get_advisory_lock(fd_b).unwrap(),
        VfsAdvisoryLock::Exclusive
    );

    // `fd_renumber(fd_c=40, fd_b=5)` closes old `fd_b` and moves `40 -> 5`.
    restored_slot.context_mut().fd_renumber(fd_c, fd_b).unwrap();
    assert_eq!(restored_slot.context().fd_tell(fd_c), Err(WASI_EBADF));
    assert_eq!(restored_slot.context().fd_tell(fd_b).unwrap(), 4);
}

#[test]
fn chk06_chk21_unlink_while_open_and_atomic_rename_over_open_file_preserve_inodes_and_quotas() {
    let engine = make_cow_engine(8);
    let base = VfsBaseLayer::empty();
    let mut vfs = CowOverlayVfs::new(Arc::clone(&base));
    let rw = WASI_RIGHTS_FD_READ | WASI_RIGHTS_FD_WRITE;

    // 1. Unlink-while-open (SQLite anonymous temp B-tree / statement journal pattern)
    let fd_anon = vfs
        .path_open(
            3,
            "/tmp/sqlite_stmt_jrnl",
            WASI_OFLAGS_CREAT,
            rw,
            rw,
            0,
            false,
            100,
        )
        .unwrap();
    let payload = vec![0x7Au8; 8_192];
    vfs.fd_write_bytes(fd_anon, &payload, 101).unwrap();
    assert_eq!(vfs.overlay_bytes_used(), 8_192);
    assert_eq!(vfs.anonymous_inode_count(), 0);

    vfs.path_unlink_file(3, "/tmp/sqlite_stmt_jrnl").unwrap();
    assert_eq!(
        vfs.path_filestat_get(3, "/tmp/sqlite_stmt_jrnl", true, 102),
        Err(WASI_ENOENT)
    );
    assert_eq!(vfs.anonymous_inode_count(), 1);
    // Unlinked open inode MUST stay charged against overlay quota so attackers cannot evade quotas!
    assert_eq!(vfs.overlay_bytes_used(), 8_192);

    let st = vfs.fd_filestat_get(fd_anon, 103).unwrap();
    assert_eq!(st.nlink, 0);
    assert_eq!(st.size, 8_192);
    assert_eq!(vfs.fd_pread_bytes(fd_anon, 4_090, 6).unwrap(), &[0x7Au8; 6]);

    // Shrink anonymous open file via `ftruncate` (`8192 -> 4096`) and verify instant quota credit!
    vfs.fd_filestat_set_size(fd_anon, 4_096, 104).unwrap();
    assert_eq!(vfs.overlay_bytes_used(), 4_096);
    assert_eq!(vfs.recompute_overlay_bytes(), 4_096);

    // 2. Atomic `path_rename` replacing an open file (`/world/new.db` -> `/world/main.db` while `fd_old_main` is open)
    let fd_old_main = vfs
        .path_open(3, "/world/main.db", WASI_OFLAGS_CREAT, rw, rw, 0, false, 110)
        .unwrap();
    vfs.fd_write_bytes(fd_old_main, b"OLD_GENERATION_DB", 111)
        .unwrap();
    let fd_new_tmp = vfs
        .path_open(3, "/world/new.db", WASI_OFLAGS_CREAT, rw, rw, 0, false, 112)
        .unwrap();
    vfs.fd_write_bytes(fd_new_tmp, b"NEW_ATOMIC_DB_V2!!", 113)
        .unwrap();
    vfs.fd_close(fd_new_tmp).unwrap();

    vfs.path_rename(3, "/world/new.db", 3, "/world/main.db", 114)
        .unwrap();
    assert_eq!(vfs.anonymous_inode_count(), 2); // both `fd_anon` and `fd_old_main` now have nlink == 0!
    assert_eq!(
        vfs.fd_pread_bytes(fd_old_main, 0, 64).unwrap(),
        b"OLD_GENERATION_DB"
    );
    assert_eq!(
        &*vfs.get_file("/world/main.db").unwrap(),
        b"NEW_ATOMIC_DB_V2!!"
    );

    // Persist mid-flight anonymous open FDs into `.wchk`, restore, and verify both survive & clean up on close!
    let (_mod, _exec, slot) = build_single_slot(
        &engine,
        r#"(module (memory (export "memory") 1 4))"#,
        vfs,
    );
    let arch = slot
        .save_checkpoint(&engine, CheckpointCompression::Zlib, |v| v.encode())
        .unwrap();
    let base2 = Arc::clone(&base);
    let mut restored = WorldSlot::restore_checkpoint(&arch, &engine, None, move |b| {
        CowOverlayVfs::decode(base2, b)
    })
    .unwrap();

    assert_eq!(restored.context().anonymous_inode_count(), 2);
    assert_eq!(
        restored.context().fd_pread_bytes(fd_anon, 0, 4).unwrap(),
        &[0x7Au8; 4]
    );
    assert_eq!(
        restored.context().fd_pread_bytes(fd_old_main, 0, 64).unwrap(),
        b"OLD_GENERATION_DB"
    );

    // Closing both anonymous FDs frees their inodes and credits their exact bytes (`4096 + 17`) back!
    let before_close_bytes = restored.context().overlay_bytes_used();
    restored.context_mut().fd_close(fd_anon).unwrap();
    restored.context_mut().fd_close(fd_old_main).unwrap();
    assert_eq!(restored.context().anonymous_inode_count(), 0);
    assert_eq!(
        restored.context().overlay_bytes_used(),
        before_close_bytes - 4_096 - 17
    );
    assert_eq!(restored.context().overlay_bytes_used(), 18); // only `NEW_ATOMIC_DB_V2!!` remains!
    assert_eq!(
        restored.context().recompute_overlay_bytes(),
        restored.context().overlay_bytes_used()
    );
}

#[test]
fn o_append_access_modes_hardlinks_symlinks_and_directory_semantics() {
    let base = VfsBaseLayer::empty();
    let mut vfs = CowOverlayVfs::new(base);
    let rw = WASI_RIGHTS_FD_READ | WASI_RIGHTS_FD_WRITE;

    // `O_APPEND` writes always append to EOF even after seeking to 0, whereas `pwrite` writes at offset.
    let fd = vfs
        .path_open(
            3,
            "/world/audit.log",
            WASI_OFLAGS_CREAT,
            rw,
            rw,
            WASI_FDFLAGS_APPEND,
            false,
            10,
        )
        .unwrap();
    vfs.fd_write_bytes(fd, b"AAA", 11).unwrap();
    vfs.fd_seek(fd, 0, 0).unwrap();
    vfs.fd_write_bytes(fd, b"BBB", 12).unwrap();
    assert_eq!(&*vfs.get_file("/world/audit.log").unwrap(), b"AAABBB");

    // Read-only FD rejects writes with `WASI_EBADF`.
    let ro_fd = vfs
        .path_open(
            3,
            "/world/audit.log",
            0,
            WASI_RIGHTS_FD_READ,
            0,
            0,
            false,
            13,
        )
        .unwrap();
    assert_eq!(vfs.fd_write_bytes(ro_fd, b"X", 14), Err(WASI_EBADF));
    assert_eq!(vfs.fd_filestat_set_size(ro_fd, 0, 14), Err(WASI_EBADF));
    vfs.fd_close(ro_fd).unwrap();

    // Hardlink shares the exact same inode without doubling `overlay_bytes_used`!
    let used_before_link = vfs.overlay_bytes_used();
    vfs.path_link(3, "/world/audit.log", 3, "/world/audit_hard.log", 15)
        .unwrap();
    assert_eq!(vfs.overlay_bytes_used(), used_before_link);
    vfs.fd_write_bytes(fd, b"CCC", 16).unwrap();
    assert_eq!(
        &*vfs.get_file("/world/audit_hard.log").unwrap(),
        b"AAABBBCCC"
    );

    // Symlink + readlink + directory `ENOTEMPTY` (`55`) check.
    vfs.path_create_directory(3, "/world/sub", 17).unwrap();
    assert_eq!(
        vfs.path_create_directory(3, "/world/sub", 18),
        Err(WASI_EEXIST)
    );
    vfs.path_symlink("/world/audit.log", 3, "/world/sub/sym.log", 19)
        .unwrap();
    assert_eq!(
        vfs.path_readlink(3, "/world/sub/sym.log").unwrap(),
        "/world/audit.log"
    );
    assert_eq!(
        &*vfs.get_file("/world/sub/sym.log").unwrap(),
        b"AAABBBCCC"
    );
    assert_eq!(
        vfs.path_remove_directory(3, "/world/sub"),
        Err(WASI_ENOTEMPTY)
    );
    vfs.path_unlink_file(3, "/world/sub/sym.log").unwrap();
    vfs.path_remove_directory(3, "/world/sub").unwrap();
    assert!(!vfs.is_dir("/world/sub"));

    // Directory open + `fd_readdir`
    let dir_fd = vfs
        .path_open(3, "/world", WASI_OFLAGS_DIRECTORY, rw, rw, 0, false, 20)
        .unwrap();
    assert_eq!(vfs.fd_read_bytes(dir_fd, 16), Err(WASI_EISDIR));
    let entries = vfs.fd_readdir(dir_fd).unwrap();
    let names: Vec<&str> = entries.iter().map(|(n, _, _)| n.as_str()).collect();
    assert_eq!(names, vec![".", "..", "audit.log", "audit_hard.log"]);
}

#[test]
fn sec18_fd_exhaustion_emfile_and_overlay_quota_efbig_enospc_containment_and_recovery() {
    let base = VfsBaseLayer::empty();
    // 4 initial FDs (0, 1, 2, 3) + 6 guest FDs = 10 max open FDs; 8 KiB max single file; 12 KiB max overlay.
    let quota = VfsResourceQuota::new()
        .with_max_open_fds(10)
        .with_max_single_file_bytes(8_192)
        .with_max_overlay_bytes(12_288)
        .with_max_overlay_entries(8);
    let mut vfs = CowOverlayVfs::with_quota(base, quota);
    let rw = WASI_RIGHTS_FD_READ | WASI_RIGHTS_FD_WRITE;

    // 1. Open 6 descriptors (`4..=9` -> total 10 open FDs); 7th open and `dup` MUST return `WASI_EMFILE` (`33`)!
    let mut opened = Vec::new();
    for i in 0..6 {
        let fd = vfs
            .path_open(
                3,
                &format!("/world/f_{i}.bin"),
                WASI_OFLAGS_CREAT,
                rw,
                rw,
                0,
                false,
                100 + i as u64,
            )
            .unwrap();
        opened.push(fd);
    }
    assert_eq!(vfs.open_fd_count(), 10);
    assert_eq!(
        vfs.path_open(3, "/world/overflow_fd.bin", WASI_OFLAGS_CREAT, rw, rw, 0, false, 200),
        Err(WASI_EMFILE)
    );
    // Rejected `O_CREAT` on `EMFILE` must NOT have leaked a file entry!
    assert!(vfs.get_file("/world/overflow_fd.bin").is_none());
    assert_eq!(vfs.fd_dup(opened[0]), Err(WASI_EMFILE));

    // Closing 1 FD immediately recovers capacity for 1 open!
    let closed_fd = opened.pop().unwrap();
    vfs.fd_close(closed_fd).unwrap();
    let reused_fd = vfs.fd_dup(opened[0]).unwrap();
    assert_eq!(reused_fd, closed_fd);
    vfs.fd_close(reused_fd).unwrap();

    // 2. Single-file cap (`max_single_file_bytes = 8_192`) -> `WASI_EFBIG` (`22`) with 0 partial mutation!
    assert_eq!(
        vfs.fd_write_bytes(opened[0], &vec![0xAA; 8_193], 210),
        Err(WASI_EFBIG)
    );
    assert_eq!(vfs.overlay_bytes_used(), 0);
    assert_eq!(vfs.fd_tell(opened[0]).unwrap(), 0);
    assert_eq!(
        vfs.fd_filestat_set_size(opened[0], 9_000, 211),
        Err(WASI_EFBIG)
    );

    // Write exact `8,192` bytes to `f_0.bin` (succeeds) and `4,096` bytes to `f_1.bin` (`12,288` total = full!).
    assert_eq!(vfs.fd_write_bytes(opened[0], &vec![0x11; 8_192], 212).unwrap(), 8_192);
    assert_eq!(vfs.fd_write_bytes(opened[1], &vec![0x22; 4_096], 213).unwrap(), 4_096);
    assert_eq!(vfs.overlay_bytes_used(), 12_288);

    // 3. Total overlay cap (`max_overlay_bytes = 12_288`) -> `+1` byte on `f_2.bin` returns `WASI_ENOSPC` (`51`)!
    assert_eq!(vfs.fd_write_bytes(opened[2], b"X", 214), Err(WASI_ENOSPC));
    assert_eq!(vfs.overlay_bytes_used(), 12_288);
    assert_eq!(vfs.get_file("/world/f_2.bin").unwrap().len(), 0);

    // Truncating `f_0.bin` down to `2,048` bytes frees `6,144` bytes immediately!
    vfs.fd_filestat_set_size(opened[0], 2_048, 215).unwrap();
    assert_eq!(vfs.overlay_bytes_used(), 6_144);
    assert_eq!(
        vfs.fd_write_bytes(opened[2], &vec![0x33; 6_144], 216).unwrap(),
        6_144
    );
    assert_eq!(vfs.overlay_bytes_used(), 12_288);
    assert_eq!(vfs.recompute_overlay_bytes(), 12_288);

    // Reopening `f_2.bin` with `WASI_OFLAGS_TRUNC` reclaims its `6,144` bytes immediately!
    let trunc_fd = vfs
        .path_open(3, "/world/f_2.bin", WASI_OFLAGS_TRUNC, rw, rw, 0, false, 217)
        .unwrap();
    assert_eq!(vfs.overlay_bytes_used(), 6_144);
    assert_eq!(vfs.recompute_overlay_bytes(), 6_144);
    vfs.fd_close(trunc_fd).unwrap();
}

#[test]
fn chk25_time_travel_world_state_diff_inspector_and_json_output() {
    let engine = make_cow_engine(16);
    let wat = r#"
    (module
      (memory (export "memory") 4 8)
      (table (export "tbl") 2 8 funcref)
      (global $g0 (export "g0") (mut i32) (i32.const 10))
      (global $g1 (mut i64) (i64.const 999))
      (func $f0 (result i32) (i32.const 1))
      (func $f1 (result i32) (i32.const 2))
      (elem (i32.const 0) $f0)
      (func (export "seed_base")
        ;; Populate chunk #10 (`40_960`) so branch B can zero it out!
        (memory.fill (i32.const 40960) (i32.const 0x55) (i32.const 4096))
        (i32.store (i32.const 0) (i32.const 0x1111))
      )
      (func (export "diverge_branch")
        ;; Zero chunk #10, dirty chunk #0 and chunk #20 (`81_920`), mutate both globals, and grow table!
        (memory.fill (i32.const 40960) (i32.const 0x00) (i32.const 4096))
        (i32.store (i32.const 0) (i32.const 0x2222))
        (i32.store (i32.const 81920) (i32.const 0x3333))
        (global.set $g0 (i32.const 42))
        (global.set $g1 (i64.const 7777))
      )
      (func (export "f1_export") (result i32) (call $f1))
    )
    "#;

    let cstore = Store::new(engine.clone());
    let module = Module::new(&cstore, wat).unwrap();
    let mut store = Store::new(engine.clone());
    let instance = Instance::new(&mut store, &module, &imports! {}).unwrap();
    let mut exec = WorldExecutor::from_single_instance(store, instance).unwrap();

    {
        let (st, inst, _, _, _) = exec.parts_mut();
        inst.exports
            .get_typed_function::<(), ()>(&*st, "seed_base")
            .unwrap()
            .call(st)
            .unwrap();
    }

    let base = VfsBaseLayer::empty();
    let rw = WASI_RIGHTS_FD_READ | WASI_RIGHTS_FD_WRITE;
    let mut vfs_a = CowOverlayVfs::new(base);
    let fd_db = vfs_a
        .path_open(3, "/world/corp.db", WASI_OFLAGS_CREAT, rw, rw, 0, false, 10)
        .unwrap();
    vfs_a.fd_write_bytes(fd_db, b"SQLITE_PAGE_1_V1", 11).unwrap();
    let fd_old = vfs_a
        .path_open(3, "/world/old.tmp", WASI_OFLAGS_CREAT, rw, rw, 0, false, 12)
        .unwrap();
    vfs_a.fd_write_bytes(fd_old, b"TEMP", 13).unwrap();
    vfs_a.fd_close(fd_old).unwrap();

    let slot_a = exec.checkpoint_slot(vfs_a.clone()).unwrap();

    // Self-diff must report `is_identical() == true`.
    let self_diff = slot_a.diff_inspect(&slot_a, Some(slot_a.context()), Some(slot_a.context()));
    assert!(self_diff.is_identical());

    // Diverge into Branch B: Wasm memory + globals + table growth + VFS WAL file creation, DB edit, unlink, and FD changes!
    {
        let tbl = exec.tables()[0].clone();
        let f1 = exec
            .main_instance()
            .exports
            .get_function("f1_export")
            .unwrap()
            .clone();
        let grown = tbl.grow(exec.store_mut(), 2, Value::FuncRef(None)).unwrap();
        tbl.set(exec.store_mut(), grown, Value::FuncRef(Some(f1)))
            .unwrap();
        let (st, inst, _, _, _) = exec.parts_mut();
        inst.exports
            .get_typed_function::<(), ()>(&*st, "diverge_branch")
            .unwrap()
            .call(st)
            .unwrap();
    }
    let mut vfs_b = vfs_a;
    vfs_b
        .fd_pwrite_bytes(fd_db, 0, b"SQLITE_PAGE_1_V2_COMMITTED", 20)
        .unwrap();
    vfs_b.fd_seek(fd_db, 128, 0).unwrap();
    vfs_b
        .fd_fdstat_set_flags(fd_db, WASI_FDFLAGS_NONBLOCK)
        .unwrap();
    let fd_wal = vfs_b
        .path_open(
            3,
            "/world/corp.db-wal",
            WASI_OFLAGS_CREAT,
            rw,
            rw,
            0,
            false,
            21,
        )
        .unwrap();
    vfs_b.fd_write_bytes(fd_wal, b"WAL_FRAME_001", 22).unwrap();
    vfs_b.path_unlink_file(3, "/world/old.tmp").unwrap();
    vfs_b.path_create_directory(3, "/world/snapshots", 23).unwrap();

    let slot_b = exec.checkpoint_slot(vfs_b).unwrap();

    let diff = slot_a.diff_inspect(&slot_b, Some(slot_a.context()), Some(slot_b.context()));
    assert!(!diff.is_identical());
    assert_eq!(diff.memory.dirty_4k_chunks, 2); // chunk #0 and chunk #20
    assert_eq!(diff.memory.zeroed_4k_chunks, 1); // chunk #10
    assert_eq!(diff.memory.sample_changed_chunk_indices, vec![0, 10, 20]);
    assert_eq!(diff.changed_globals.len(), 2);
    assert_eq!(diff.tables.len(), 1);
    assert_eq!(diff.tables[0].size_before, 2);
    assert_eq!(diff.tables[0].size_after, 4);
    assert_eq!(diff.tables[0].changed_funcref_slots, 1);

    let vdiff = diff.vfs.as_ref().unwrap();
    assert_eq!(vdiff.created_files.len(), 1);
    assert_eq!(vdiff.created_files[0].path, "/world/corp.db-wal");
    assert_eq!(vdiff.modified_files.len(), 1);
    assert_eq!(vdiff.modified_files[0].path, "/world/corp.db");
    assert_eq!(vdiff.modified_files[0].size_before, Some(16));
    assert_eq!(vdiff.modified_files[0].size_after, 26);
    assert_ne!(
        vdiff.modified_files[0].blake3_before.as_deref(),
        Some(vdiff.modified_files[0].blake3_after.as_str())
    );
    assert_eq!(vdiff.deleted_files, vec!["/world/old.tmp".to_string()]);
    assert_eq!(vdiff.created_dirs, vec!["/world/snapshots".to_string()]);
    assert!(
        vdiff
            .open_fd_changes
            .iter()
            .any(|c| c.fd == fd_db && c.change == "modified" && c.offset_after == Some(128))
    );
    assert!(
        vdiff
            .open_fd_changes
            .iter()
            .any(|c| c.fd == fd_wal && c.change == "opened")
    );
    let _ = VfsAccessMode::ReadWrite;

    let json = diff.to_json_pretty();
    assert!(json.contains("\"dirty_4k_chunks\": 2"));
    assert!(json.contains("\"zeroed_4k_chunks\": 1"));
    assert!(json.contains("\"/world/corp.db-wal\""));
    assert!(json.contains("\"/world/corp.db\""));
    assert!(json.contains("\"/world/old.tmp\""));
}
