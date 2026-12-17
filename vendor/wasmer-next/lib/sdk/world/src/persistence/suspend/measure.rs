use super::*;
use crate::{Value::I32, admission::memory_counters};
use sha2::{Digest, Sha256};
use std::{fs, time::Instant};

const LANES: usize = 257;
const GUEST: &str = r#"(module
  (memory (export "memory") 8 8)
  (global $g (mut i32) (i32.const 0))
  (func (export "prepare") (param $seed i32)
    local.get $seed global.set $g
    i32.const 0 local.get $seed i32.const 524288 memory.fill
    i32.const 0 local.get $seed i32.store)
  (func (export "next") (result i32)
    global.get $g i32.const 0 i32.load i32.add
    i32.const 524287 i32.load8_u i32.add))"#;

enum Entry {
    Active(World),
    Asleep(SuspendedWorld),
}

#[test]
#[ignore = "run with benchmarks/wlk/suspend_world.py"]
fn release_and_wake() -> Result<(), Error> {
    let disk = std::env::var_os("WORLD_PARK").is_some();
    let root = tempfile::tempdir()?;
    let start = memory_counters()?;
    let setup = Instant::now();
    let template = World::create(GUEST)?;
    let mut worlds = Vec::with_capacity(LANES);
    for index in 1..=LANES {
        let mut branch = template.fork();
        branch.call("prepare", &[I32(index as i32)])?;
        worlds.push(branch);
    }
    let setup_ns = setup.elapsed().as_nanos();
    let before = memory_counters()?;
    let mut sleep_ns = Vec::with_capacity(LANES);
    let mut entries = Vec::with_capacity(LANES);
    for world in worlds {
        let t = Instant::now();
        let entry = if disk {
            Entry::Asleep(world.suspend(root.path()).map_err(|e| e.error)?)
        } else {
            Entry::Active(world)
        };
        entries.push(entry);
        sleep_ns.push(t.elapsed().as_nanos());
    }
    let live = memory_counters()?;
    let mut bytes = 0;
    let mut files = 0;
    for item in fs::read_dir(root.path())? {
        bytes += item?.metadata()?.len();
        files += 1;
    }
    assert_eq!(files, if disk { LANES } else { 0 });
    let mut sha = Sha256::new();
    let mut wake_ns = Vec::with_capacity(LANES);
    let mut turn_ns = Vec::with_capacity(LANES);
    let mut restored = Vec::with_capacity(LANES);
    for (i, entry) in entries.into_iter().enumerate() {
        let t = Instant::now();
        let mut world = match entry {
            Entry::Active(world) => world,
            Entry::Asleep(idle) => idle.resume().map_err(|e| e.error)?,
        };
        wake_ns.push(t.elapsed().as_nanos());
        let result = world.call("next", &[])?;
        turn_ns.push(t.elapsed().as_nanos());
        let seed = (i + 1) as i32;
        assert_eq!(result.as_ref(), &[I32(2 * seed + (seed & 255))]);
        sha.update(world.image.memory().as_slice());
        restored.push(world);
    }
    assert!(fs::read_dir(root.path())?.next().is_none());
    let awake = memory_counters()?;
    std::hint::black_box(&restored);
    let sha256: [u8; 32] = sha.finalize().into();
    println!(
        "WLK_RESULT {}",
        serde_json::json!({
            "start": start, "before": before, "live": live, "awake": awake,
            "setup_ns": setup_ns, "files": files, "bytes": bytes, "sleep_ns": sleep_ns,
            "wake_ns": wake_ns, "cold": turn_ns[0], "warm": &turn_ns[1..],
            "elapsed_ns": turn_ns[1..].iter().sum::<u128>(), "sha256": sha256,
        })
    );
    Ok(())
}
