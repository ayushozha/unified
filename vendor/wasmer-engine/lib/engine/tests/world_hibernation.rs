#![cfg(all(feature = "sys", feature = "wat", unix))]
//! AGT-21: hibernate a world to a file and wake it by mapping memory on demand.

use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::Path;

use wasmer_engine::sys::{BaseTunables, NativeEngineExt};
use wasmer_engine::{
    Engine, HibernateOptions, HibernationBaseImage, HibernationError, Imports, Instance,
    InstanceGroupMultiplexer, Memory, MemoryStyle, MemoryType, Module, Pages, Store, Table,
    TableType, Type, Value, WakeOptions, WakeVerification, WorldExecutor, WorldSlot,
    verify_hibernation_image,
};

const WAT: &str = r#"
(module
  (import "env" "memory" (memory 16 64))
  (import "env" "__indirect_function_table" (table 4 64 funcref))
  (global $acc (mut i64) (i64.const 1000))
  (func $bump (export "bump") (param $x i32) (result i32)
    (global.set $acc (i64.add (global.get $acc) (i64.extend_i32_s (local.get $x))))
    (i32.wrap_i64 (global.get $acc)))
  (elem (i32.const 0) $bump)
  (func (export "write_word") (param $off i32) (param $v i32)
    (i32.store (local.get $off) (local.get $v)))
  (func (export "read_word") (param $off i32) (result i32)
    (i32.load (local.get $off)))
  (func (export "grow_mem") (param $d i32) (result i32) (memory.grow (local.get $d)))
)
"#;

fn engine() -> Engine {
    let mut engine = Engine::default();
    engine.set_tunables(BaseTunables::new().with_memory_style(MemoryStyle::Dynamic {
        offset_guard_size: 0,
    }));
    engine
}

fn executor(engine: &Engine, module: &Module) -> InstanceGroupMultiplexer {
    let mut store = Store::new(engine.clone());
    let pages = |n| Pages::try_from_pages(n).unwrap();
    let ty = MemoryType::new(pages(16), Some(pages(64)), false).unwrap();
    let (memory, _) = Memory::new_cow(&mut store, ty, pages(64)).unwrap();
    let table = Table::new(
        &mut store,
        TableType::new(Type::FuncRef, 4, Some(64)),
        Value::FuncRef(None),
    )
    .unwrap();
    let mut imports = Imports::new();
    imports.define("env", "memory", memory.clone());
    imports.define("env", "__indirect_function_table", table.clone());
    let instance = Instance::new(&mut store, module, &imports).unwrap();
    WorldExecutor::new(store, memory, instance, Vec::new(), vec![table]).unwrap()
}

fn call(exec: &mut InstanceGroupMultiplexer, name: &str, a: i32, b: i32) -> i32 {
    let (store, inst, _, _, _) = exec.parts_mut();
    match name {
        "write_word" => {
            let f = inst
                .exports
                .get_typed_function::<(i32, i32), ()>(&*store, name)
                .unwrap();
            f.call(store, a, b).unwrap();
            0
        }
        _ => {
            let f = inst
                .exports
                .get_typed_function::<i32, i32>(&*store, name)
                .unwrap();
            f.call(store, a).unwrap()
        }
    }
}

/// A world with sparse memory, a mutated global, a grown heap and a context.
fn build_world(
    engine: &Engine,
    module: &Module,
    seed: i32,
) -> (InstanceGroupMultiplexer, WorldSlot<Vec<u8>>) {
    let mut exec = executor(engine, module);
    assert_eq!(call(&mut exec, "grow_mem", 2, 0), 16);
    for i in 0..64 {
        call(&mut exec, "write_word", 4096 * 7 + i * 4, seed * 1000 + i);
    }
    call(&mut exec, "write_word", 17 * 65536 + 12, seed);
    call(&mut exec, "bump", seed, 0);
    let slot = exec
        .checkpoint_slot(format!("ctx-{seed}").into_bytes())
        .unwrap();
    (exec, slot)
}

#[allow(
    clippy::ptr_arg,
    reason = "must match the `&C` context callback with C = Vec<u8>"
)]
fn encode(ctx: &Vec<u8>) -> Result<Vec<u8>, String> {
    Ok(ctx.clone())
}

fn decode(bytes: &[u8]) -> Result<Vec<u8>, String> {
    Ok(bytes.to_vec())
}

fn fast_options() -> HibernateOptions {
    HibernateOptions {
        durable: false,
        drop_page_cache: false,
    }
}

fn wake(
    engine: &Engine,
    path: &Path,
    options: &WakeOptions,
) -> Result<WorldSlot<Vec<u8>>, HibernationError> {
    WorldSlot::wake_from_file(engine, path, options, decode)
}

#[test]
fn hibernate_and_wake_preserves_memory_globals_and_context() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine();
    let module = Module::new(&Store::new(engine.clone()), WAT).unwrap();
    let (mut exec, slot) = build_world(&engine, &module, 7);
    let path = dir.path().join("w7.whib");
    let receipt = slot
        .hibernate_to_file(&engine, &path, HibernateOptions::default(), encode)
        .unwrap();
    assert_eq!(receipt.used_pages, Pages::try_from_pages(18).unwrap());
    // Two 4 KiB chunks hold data; everything else is a hole.
    assert_eq!(receipt.non_zero_chunks, 2);
    let meta = std::fs::metadata(&path).unwrap();
    assert_eq!(meta.len(), receipt.file_bytes);
    assert_eq!(
        meta.mode() & 0o777,
        0o600,
        "images are private to the owner"
    );
    assert!(
        meta.blocks() * 512 < receipt.file_bytes / 4,
        "zero pages must be holes: {} allocated of {}",
        meta.blocks() * 512,
        receipt.file_bytes
    );
    let original = slot.memory().as_slice().to_vec();
    drop(slot);

    // Change the running world so the wake must really restore it.
    call(&mut exec, "write_word", 4096 * 7, -1);
    call(&mut exec, "bump", 1, 0);

    let options = WakeOptions {
        expected_world_state_digest: Some(receipt.world_state_digest),
        ..WakeOptions::default()
    };
    let woken = wake(&engine, &path, &options).unwrap();
    assert!(woken.memory().is_file_backed());
    assert_eq!(woken.context(), b"ctx-7");
    assert_eq!(woken.memory().as_slice(), &original[..]);
    exec.mount_slot(&woken).unwrap();
    assert_eq!(call(&mut exec, "read_word", 4096 * 7 + 8, 0), 7002);
    assert_eq!(call(&mut exec, "read_word", 17 * 65536 + 12, 0), 7);
    assert_eq!(call(&mut exec, "bump", 0, 0), 1007, "global restored");
    // Guest writes after wake stay private to this process.
    call(&mut exec, "write_word", 4096 * 7, 99);
    let again = wake(&engine, &path, &options).unwrap();
    assert_eq!(again.memory().as_slice(), &original[..]);
    verify_hibernation_image(&path).unwrap();
}

#[test]
fn many_worlds_wake_in_mixed_order() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine();
    let module = Module::new(&Store::new(engine.clone()), WAT).unwrap();
    let mut receipts = Vec::new();
    let (mut exec, _) = build_world(&engine, &module, 0);
    for seed in 1..=12 {
        let (_, slot) = build_world(&engine, &module, seed);
        let path = dir.path().join(format!("w{seed}.whib"));
        receipts.push((
            seed,
            slot.hibernate_to_file(&engine, &path, fast_options(), encode)
                .unwrap(),
        ));
    }
    for &i in &[5usize, 0, 11, 3, 8, 1, 10, 2, 9, 4, 7, 6, 5, 0] {
        let (seed, receipt) = &receipts[i];
        let options = WakeOptions {
            expected_world_state_digest: Some(receipt.world_state_digest),
            ..WakeOptions::default()
        };
        let slot = wake(&engine, &receipt.path, &options).unwrap();
        exec.mount_slot(&slot).unwrap();
        assert_eq!(
            call(&mut exec, "read_word", 4096 * 7 + 4, 0),
            seed * 1000 + 1
        );
        assert_eq!(call(&mut exec, "bump", 0, 0), 1000 + seed);
        assert_eq!(slot.context(), format!("ctx-{seed}").as_bytes());
    }
    // A valid image of another world is refused by digest.
    let wrong = WakeOptions {
        expected_world_state_digest: Some(receipts[0].1.world_state_digest),
        ..WakeOptions::default()
    };
    assert!(matches!(
        wake(&engine, &receipts[1].1.path, &wrong),
        Err(HibernationError::StateMismatch { .. })
    ));
}

fn corrupt_copy(src: &Path, dst: &Path, edit: impl FnOnce(&std::fs::File, u64)) {
    std::fs::copy(src, dst).unwrap();
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(dst)
        .unwrap();
    let len = f.metadata().unwrap().len();
    edit(&f, len);
}

fn flip(f: &std::fs::File, at: u64) {
    let mut b = [0u8; 1];
    f.read_exact_at(&mut b, at).unwrap();
    b[0] ^= 0x5A;
    f.write_all_at(&b, at).unwrap();
}

#[test]
fn damaged_images_are_refused_with_typed_errors() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine();
    let module = Module::new(&Store::new(engine.clone()), WAT).unwrap();
    let (_, slot) = build_world(&engine, &module, 3);
    let good = dir.path().join("good.whib");
    let receipt = slot
        .hibernate_to_file(&engine, &good, fast_options(), encode)
        .unwrap();
    let full = WakeOptions {
        verification: WakeVerification::Full,
        ..WakeOptions::default()
    };
    let fast = WakeOptions::default();
    let memory_byte = receipt.header_bytes + 4096 * 7 + 3;
    let bytes = std::fs::read(&good).unwrap();
    let context_at = bytes.windows(5).position(|w| w == b"ctx-3").unwrap() as u64 + 4;

    type Damage = Box<dyn FnOnce(&std::fs::File, u64)>;
    let cases: Vec<(&str, Damage)> = vec![
        ("magic", Box::new(|f, _| flip(f, 0))),
        ("header", Box::new(|f, _| flip(f, 20))),
        ("context", Box::new(move |f, _| flip(f, context_at))),
        (
            "truncated",
            Box::new(|f, len| f.set_len(len - 65536).unwrap()),
        ),
        ("tiny", Box::new(|f, _| f.set_len(5).unwrap())),
        ("empty", Box::new(|f, _| f.set_len(0).unwrap())),
        (
            "trailing",
            Box::new(|f, len| f.set_len(len + 4096).unwrap()),
        ),
    ];
    for (name, edit) in cases {
        let bad = dir.path().join(format!("{name}.whib"));
        corrupt_copy(&good, &bad, edit);
        for opts in [&fast, &full] {
            let err = wake(&engine, &bad, opts)
                .err()
                .unwrap_or_else(|| panic!("{name} accepted"));
            match (name, &err) {
                ("truncated" | "tiny" | "empty", HibernationError::Truncated { .. }) => {}
                ("magic" | "header" | "context" | "trailing", HibernationError::Corrupt(_)) => {}
                _ => panic!("{name}: unexpected error {err}"),
            }
        }
        assert!(verify_hibernation_image(&bad).is_err());
    }

    // A changed memory byte is caught by full verification, before mapping.
    let bad = dir.path().join("memory.whib");
    corrupt_copy(&good, &bad, |f, _| flip(f, memory_byte));
    assert!(matches!(
        wake(&engine, &bad, &full),
        Err(HibernationError::Corrupt(_))
    ));
    assert!(matches!(
        verify_hibernation_image(&bad),
        Err(HibernationError::Corrupt(_))
    ));
    // The metadata-only fast path does not read memory, by design.
    assert!(wake(&engine, &bad, &fast).is_ok());

    assert!(matches!(
        wake(&engine, &dir.path().join("missing.whib"), &fast),
        Err(HibernationError::Io { .. })
    ));
    // Context decode failures are typed too.
    assert!(matches!(
        WorldSlot::<Vec<u8>>::wake_from_file(&engine, &good, &fast, |_| Err("bad".into())),
        Err(HibernationError::Context(_))
    ));
}

#[cfg(feature = "cranelift")]
#[test]
fn image_from_another_engine_is_incompatible() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine();
    let module = Module::new(&Store::new(engine.clone()), WAT).unwrap();
    let (_, slot) = build_world(&engine, &module, 4);
    let path = dir.path().join("w.whib");
    slot.hibernate_to_file(&engine, &path, fast_options(), encode)
        .unwrap();
    let mut fuel = wasmer_engine::sys::Cranelift::default();
    fuel.enable_fuel_metering(true);
    let other = Engine::from(fuel);
    assert_ne!(engine.deterministic_id(), other.deterministic_id());
    assert!(matches!(
        wake(&other, &path, &WakeOptions::default()),
        Err(HibernationError::Incompatible(_))
    ));
}

#[test]
fn rehibernating_replaces_the_image_atomically_while_old_mapping_lives() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine();
    let module = Module::new(&Store::new(engine.clone()), WAT).unwrap();
    let (mut exec, slot) = build_world(&engine, &module, 9);
    let path = dir.path().join("w.whib");
    slot.hibernate_to_file(&engine, &path, fast_options(), encode)
        .unwrap();
    drop(slot);
    let woken = wake(&engine, &path, &WakeOptions::default()).unwrap();
    exec.mount_slot(&woken).unwrap();
    call(&mut exec, "write_word", 4096 * 7, 4242);
    let next = exec.checkpoint_slot(b"ctx-9b".to_vec()).unwrap();
    let receipt = next
        .hibernate_to_file(&engine, &path, fast_options(), encode)
        .unwrap();
    // The first mapping still reads the first image.
    assert_eq!(
        &woken.memory().as_slice()[4096 * 7..4096 * 7 + 4],
        &9000i32.to_le_bytes()
    );
    let newer = wake(
        &engine,
        &path,
        &WakeOptions {
            expected_world_state_digest: Some(receipt.world_state_digest),
            ..WakeOptions::default()
        },
    )
    .unwrap();
    assert_eq!(
        &newer.memory().as_slice()[4096 * 7..4096 * 7 + 4],
        &4242i32.to_le_bytes()
    );
    let leftovers: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "no temporary files left behind");
}

#[test]
fn delta_images_store_only_changed_pages_and_wake_over_their_base() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine();
    let module = Module::new(&Store::new(engine.clone()), WAT).unwrap();
    // The base: a world with data in many pages, at 16 Wasm pages.
    let mut exec = executor(&engine, &module);
    for page in 0..16 {
        call(&mut exec, "write_word", page * 65536 + 100, page + 1);
    }
    let base_slot = exec.checkpoint_slot(b"base".to_vec()).unwrap();
    let base = dir.path().join("base.whib");
    let base_receipt = base_slot
        .hibernate_to_file(&engine, &base, fast_options(), encode)
        .unwrap();
    let base_image = HibernationBaseImage::open(&engine, &base).unwrap();
    // The world: one page changed, one page cleared, memory grown past the base.
    exec.mount_slot(&base_slot).unwrap();
    call(&mut exec, "write_word", 3 * 65536 + 100, -3);
    call(&mut exec, "write_word", 5 * 65536 + 100, 0);
    assert_eq!(call(&mut exec, "grow_mem", 2, 0), 16);
    call(&mut exec, "write_word", 17 * 65536 + 12, 77);
    call(&mut exec, "bump", 5, 0);
    let slot = exec.checkpoint_slot(b"ctx-delta".to_vec()).unwrap();
    let original = slot.memory().as_slice().to_vec();
    let path = dir.path().join("delta.whib");
    let full_path = dir.path().join("full.whib");
    let receipt = slot
        .hibernate_delta_to_file(&engine, &base_image, &path, fast_options(), encode)
        .unwrap();
    let full = slot
        .hibernate_to_file(&engine, &full_path, fast_options(), encode)
        .unwrap();
    assert_eq!(
        receipt.world_state_digest, full.world_state_digest,
        "same world"
    );
    let page = wasmer_engine::host_page_size() as u64;
    assert_eq!(
        receipt.non_zero_chunks * 4096,
        3 * page,
        "three changed host pages are stored"
    );
    assert_eq!(
        std::fs::metadata(&path).unwrap().len(),
        receipt.header_bytes + 3 * page
    );
    drop(slot);

    call(&mut exec, "write_word", 3 * 65536 + 100, 1);
    for verification in [WakeVerification::Metadata, WakeVerification::Full] {
        let options = WakeOptions {
            expected_world_state_digest: Some(receipt.world_state_digest),
            verification,
            ..WakeOptions::default()
        };
        let woken =
            WorldSlot::wake_delta_from_file(&engine, &path, &base_image, &options, decode).unwrap();
        assert!(woken.memory().is_file_backed());
        assert_eq!(woken.memory().as_slice(), &original[..]);
        assert_eq!(woken.context(), b"ctx-delta");
        exec.mount_slot(&woken).unwrap();
        assert_eq!(call(&mut exec, "read_word", 3 * 65536 + 100, 0), -3);
        assert_eq!(call(&mut exec, "read_word", 5 * 65536 + 100, 0), 0);
        assert_eq!(call(&mut exec, "read_word", 9 * 65536 + 100, 0), 10);
        assert_eq!(call(&mut exec, "read_word", 17 * 65536 + 12, 0), 77);
        assert_eq!(call(&mut exec, "bump", 0, 0), 1005);
        // A fork of the woken world maps the same files.
        let fork = woken.memory().fork_cow().unwrap();
        assert_eq!(fork.as_slice(), &original[..]);
    }

    // Wrong entry points and a wrong base are refused before mapping.
    let fast = WakeOptions::default();
    assert!(matches!(
        wake(&engine, &path, &fast),
        Err(HibernationError::Incompatible(_))
    ));
    assert!(matches!(
        WorldSlot::wake_delta_from_file(&engine, &full_path, &base_image, &fast, decode),
        Err(HibernationError::Incompatible(_))
    ));
    let other_base = HibernationBaseImage::open(&engine, &full_path).unwrap();
    assert!(matches!(
        WorldSlot::wake_delta_from_file(&engine, &path, &other_base, &fast, decode),
        Err(HibernationError::StateMismatch { .. })
    ));
    assert!(matches!(
        HibernationBaseImage::open(&engine, &path),
        Err(HibernationError::Incompatible(_))
    ));
    assert!(verify_hibernation_image(&path).is_err());
    assert_ne!(base_receipt.world_state_digest, receipt.world_state_digest);

    // A changed stored byte is caught by full verification; a cut file and a
    // damaged extent table are caught by the metadata check.
    let full_check = WakeOptions {
        verification: WakeVerification::Full,
        ..WakeOptions::default()
    };
    let bad = dir.path().join("bad.whib");
    corrupt_copy(&path, &bad, |f, _| flip(f, receipt.header_bytes + 7));
    assert!(matches!(
        WorldSlot::wake_delta_from_file(&engine, &bad, &base_image, &full_check, decode),
        Err(HibernationError::Corrupt(_))
    ));
    corrupt_copy(&path, &bad, |f, len| f.set_len(len - 4096).unwrap());
    assert!(matches!(
        WorldSlot::wake_delta_from_file(&engine, &bad, &base_image, &fast, decode),
        Err(HibernationError::Truncated { .. })
    ));
    let bytes = std::fs::read(&path).unwrap();
    let extents_at = bytes.windows(9).position(|w| w == b"ctx-delta").unwrap() as u64 + 9;
    corrupt_copy(&path, &bad, |f, _| flip(f, extents_at + 1));
    let err = WorldSlot::wake_delta_from_file(&engine, &bad, &base_image, &fast, decode).err();
    assert!(matches!(err, Some(HibernationError::Corrupt(_))), "{err:?}");
}

#[test]
fn working_set_is_a_hint_that_never_changes_a_woken_world() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine();
    let module = Module::new(&Store::new(engine.clone()), WAT).unwrap();
    let (mut exec, slot) = build_world(&engine, &module, 3);
    let path = dir.path().join("w3.whib");
    let receipt = slot
        .hibernate_to_file(&engine, &path, fast_options(), encode)
        .unwrap();
    let original = slot.memory().as_slice().to_vec();
    drop(slot);
    let options = WakeOptions {
        expected_world_state_digest: Some(receipt.world_state_digest),
        prefetch: false,
        ..WakeOptions::default()
    };

    let first = wake(&engine, &path, &options).unwrap();
    exec.mount_slot(&first).unwrap();
    assert_eq!(call(&mut exec, "read_word", 17 * 65536 + 12, 0), 3);
    let set = first.working_set().unwrap();
    let total = original.len() as u64;
    assert!(!set.is_empty(), "the request read at least one page");
    assert!(set.iter().all(|&(at, len)| len > 0 && at + len <= total));
    drop(first);

    // A recorded set, an empty one and one full of nonsense all leave the
    // next wake byte-identical and still an unmodified file mapping.
    for ranges in [
        set,
        Vec::new(),
        vec![
            (1, 1),
            (total - 1, u64::MAX),
            (u64::MAX, 7),
            (total * 4, 4096),
        ],
    ] {
        let woken = wake(&engine, &path, &options).unwrap();
        woken.prefetch_working_set(&ranges);
        assert!(woken.memory().is_file_backed());
        assert_eq!(woken.memory().as_slice(), &original[..]);
        exec.mount_slot(&woken).unwrap();
        assert_eq!(call(&mut exec, "read_word", 17 * 65536 + 12, 0), 3);
    }
}
