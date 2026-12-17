//! Verify the same module startup, Python states and store cleanup on each OS.
use super::*;
use crate::{
    PY_BRIDGE_SETUP, env_boot, env_step, query_process_memory_bytes, test_world::python_world,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::time::Instant;

#[test]
fn start_sees_zero_and_restore_discards_the_initializers() {
    let mut store = Store::default();
    let wat = r#"(module
        (import "env" "memory" (memory 1 2))
        (data (i32.const 8) "init")
        (global $saved (export "saved") (mut i32) (i32.const -1))
        (func $start
            (global.set $saved (i32.load (i32.const 32)))
            (i32.store (i32.const 32) (i32.const 99)))
        (start $start))"#;
    let module = Module::new(&store, wat).expect("compile");
    let mut live = CowMemoryBuffer::allocate(mk_pages(2), mk_pages(1)).expect("allocate");
    live.write_bytes(8, b"snap").expect("data");
    live.write_bytes(32, b"test").expect("word");
    let snapshot = live.fork_cow().expect("capture");
    let ty = MemoryType::new(1u32, Some(2), false).expect("type");
    let style = store.engine().tunables().memory_style(&ty);
    let memory =
        CowLinearMemory::new_zeroed_for_snapshot(&snapshot, ty, mk_pages(2), style).expect("blank");
    let base = memory.base_ptr();
    let host = Memory::from_cow(&mut store, memory.clone()).expect("register");
    let mut imports = Imports::new();
    imports.define("env", "memory", host);
    let instance = Instance::new(&mut store, &module, &imports).expect("start");
    assert_eq!(
        instance
            .exports
            .get_global("saved")
            .expect("export")
            .get(&mut store),
        Value::I32(0)
    );
    memory.with_slice(|bytes| {
        assert_eq!(&bytes[8..12], b"init");
        assert_eq!(bytes[32], 99);
    });
    memory.rewind_from(&snapshot).expect("restore");
    assert_eq!(memory.base_ptr(), base);
    memory.with_slice(|bytes| assert_eq!(bytes, snapshot.as_slice()));
}

const STATE: &str = include_str!("../../../fork_probe.py");

fn fingerprint(pool: &mut ThreadWorldPool, world: &mut PooledPythonWorld) -> String {
    let (status, out) = pool.exec_python(world, "print(fork_state(_ENV),flush=True)");
    assert_eq!(status, 0, "{out}");
    let line = out.trim();
    assert!(
        line.len() == 64 && line.bytes().all(|c| c.is_ascii_hexdigit()),
        "{out}"
    );
    line.into()
}

fn mark(label: &str) {
    println!("FORK_{label} {}", json!(query_process_memory_bytes()));
}

#[test]
#[ignore = "requires the verified WASIX interpreter and standard library"]
fn python_and_sqlite() {
    let mode = std::env::var("UNIFIED_FORK_MODE").expect("mode");
    assert!(mode == "blank" || mode == "image");
    let image = mode == "image";
    let start = Instant::now();
    let (mut pool, mut parent) = python_world();
    let (rc, text) = pool.exec_python(&mut parent, &format!("{PY_BRIDGE_SETUP}\n{STATE}"));
    assert_eq!(rc, 0, "{text}");
    let initial = pool.snapshot(&parent);
    env_boot(&mut pool, &mut parent, &initial, 20261215, false, 1200);
    drop(initial);
    let begin = Instant::now();
    let snap = pool.snapshot(&parent);
    let capture = begin.elapsed().as_nanos();
    let setup = start.elapsed().as_nanos();
    let mut expected = Vec::new();
    for lane in 0..crate::ACT_DIM {
        pool.rewind(&mut parent, &snap);
        let step = env_step(&mut pool, &mut parent, lane);
        assert!(!step.done);
        expected.push((step, fingerprint(&mut pool, &mut parent)));
    }
    let distinct: BTreeSet<_> = expected.iter().map(|(_, h)| h).collect();
    assert_eq!(distinct.len(), crate::ACT_DIM);
    pool.rewind(&mut parent, &snap);
    let original = fingerprint(&mut pool, &mut parent);
    pool.store.reclaim();
    let base_count = pool.store.object_stats().live_instances;
    mark("START");
    let mut forks = Vec::new();
    let mut worlds = Vec::new();
    for _ in 0..expected.len() {
        let started = Instant::now();
        let world = if image {
            pool.try_fork_world(&snap, 0).expect("image fork")
        } else {
            let ty = python_memory_type(snap.mem_snap.used_pages());
            let (host, mem) =
                Memory::new_cow(&mut pool.store, ty, mk_pages(PY_MAX_PAGES)).expect("blank heap");
            pool.try_fork_with_memory(&snap, 0, host, mem)
                .expect("ordinary fork")
        };
        forks.push(started.elapsed().as_nanos());
        // Give each mapping the same residency before measuring proportional use.
        world
            .mem
            .with_slice(|bytes| assert_eq!(bytes, snap.mem_snap.as_slice()));
        worlds.push(world);
    }
    mark("STANDBY");
    for (lane, (world, (step, hash))) in worlds.iter_mut().zip(&expected).enumerate() {
        assert_eq!(env_step(&mut pool, world, lane), *step);
        assert_eq!(&fingerprint(&mut pool, world), hash);
    }
    mark("LIVE");
    const SAMPLES: usize = 5001;
    let mut steps = Vec::with_capacity(SAMPLES);
    let mut resets = Vec::with_capacity(SAMPLES);
    let mut digest = Sha256::new();
    for i in 0..SAMPLES {
        let lane = i % worlds.len();
        let action = (lane + 1 + i / worlds.len()) % expected.len();
        let world = &mut worlds[lane];
        let begin = Instant::now();
        pool.rewind(world, &snap);
        let elapsed = begin.elapsed().as_nanos();
        let result = env_step(&mut pool, world, action);
        steps.push(begin.elapsed().as_nanos());
        resets.push(elapsed);
        assert_eq!(result, expected[action].0);
        let hash = fingerprint(&mut pool, world);
        assert_eq!(hash, expected[action].1);
        digest.update(hash);
    }
    drop(worlds);
    pool.store.reclaim();
    assert_eq!(pool.store.object_stats().live_instances, base_count);
    assert_eq!(fingerprint(&mut pool, &mut parent), original);
    mark("RELEASED");
    let sha = format!("{:x}", digest.finalize());
    let hashes: Vec<_> = expected.into_iter().map(|(_, h)| h).collect();
    println!(
        "FORK_META {}",
        json!([
            setup,
            capture,
            snap.mem_snap.byte_len(),
            forks,
            hashes,
            sha,
            crate::EXPECTED_UNMODIFIED_PYTHON_SHA256
        ])
    );
    for (name, series) in [("STEP", steps), ("RESET", resets)] {
        for block in series.chunks(80) {
            println!("FORK_{name} {block:?}");
        }
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
#[ignore = "requires verified Python fixtures and Linux process counters"]
fn reclaim_repeated_forks() {
    const CYCLES: usize = 32;
    let (mut pool, mut parent) = python_world();
    let (rc, text) = pool.exec_python(&mut parent, &format!("{PY_BRIDGE_SETUP}\n{STATE}"));
    assert_eq!(rc, 0, "{text}");
    let initial = pool.snapshot(&parent);
    env_boot(&mut pool, &mut parent, &initial, 20261215, false, 1200);
    drop(initial);
    let snap = pool.snapshot(&parent);
    let original = fingerprint(&mut pool, &mut parent);
    pool.store.reclaim();
    let base = pool.store.object_stats();
    let mut slots = None;
    let mut expected = None;
    mark("BEFORE_CYCLES");
    for cycle in 0..CYCLES {
        let mut worlds = Vec::with_capacity(crate::ACT_DIM);
        let mut hashes = Vec::with_capacity(crate::ACT_DIM);
        for lane in 0..crate::ACT_DIM {
            let mut world = pool.try_fork_world(&snap, 0).expect("image fork");
            assert!(!env_step(&mut pool, &mut world, lane).done);
            hashes.push(fingerprint(&mut pool, &mut world));
            worlds.push(world);
        }
        assert_eq!(hashes.iter().collect::<BTreeSet<_>>().len(), crate::ACT_DIM);
        assert_eq!(&hashes, expected.get_or_insert_with(|| hashes.clone()));
        let active = query_process_memory_bytes();
        drop(worlds);
        assert!(pool.store.reclaim() > 0);
        let stats = pool.store.object_stats();
        assert_eq!(stats.total_live_objects(), base.total_live_objects());
        assert_eq!(stats.table_elements_used, base.table_elements_used);
        let capacity = stats.total_capacity_slots();
        assert_eq!(capacity, *slots.get_or_insert(capacity));
        assert_eq!(fingerprint(&mut pool, &mut parent), original);
        println!(
            "FORK_CYCLE {}",
            json!([
                cycle,
                active,
                query_process_memory_bytes(),
                capacity,
                stats.total_live_objects()
            ])
        );
    }
    println!("FORK_HASHES {}", json!(expected.unwrap()));
    mark("BEFORE_TRIM");
    // SAFETY: glibc accepts any padding. Probe unused allocator pages only
    // after all cycles, outside the ordinary fork path and all timed turns.
    unsafe {
        libc::malloc_trim(0);
    }
    mark("AFTER_TRIM");
    assert_eq!(fingerprint(&mut pool, &mut parent), original);
}
