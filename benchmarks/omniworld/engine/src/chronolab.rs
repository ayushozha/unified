//! Live, unmodified WASIX packages in one checkpointable CPython interpreter.
use crate::{PooledPythonWorld, ThreadWorldPool};
use serde_json::Value;
use std::time::Instant;

fn exec(pool: &mut ThreadWorldPool, world: &mut PooledPythonWorld, code: &str) -> String {
    let (rc, log) = pool.try_exec_python(world, code).expect("guest ran");
    assert_eq!(rc, 0, "{log}");
    log.trim().to_owned()
}

fn initialized() -> (ThreadWorldPool, PooledPythonWorld) {
    let (mut pool, mut world) = crate::test_world::with_wheels(Some("chronolab-wheels"));
    exec(&mut pool, &mut world, include_str!("../../chronolab.py"));
    (pool, world)
}

fn state(pool: &mut ThreadWorldPool, world: &mut PooledPythonWorld) -> Value {
    let raw = exec(pool, world, "state_json(s)");
    serde_json::from_str(&raw).expect("stream fingerprint")
}

#[test]
#[ignore = "requires the full pinned ChronoLab wheel mount"]
fn native_models() {
    let start = Instant::now();
    let (mut pool, mut world) = initialized();
    let versions = exec(&mut pool, &mut world, "print(*PACKAGES, flush=True)");
    println!(
        "Packages {versions}, {} native extensions in {:?}",
        world.side_instances.len(),
        start.elapsed()
    );
    assert_eq!(versions, "2.5.1 3.0.4 1.8.0 3.53.3");
    exec(
        &mut pool,
        &mut world,
        "s=open_stream(13)\nassert len(s.frame)==ROWS and s.db.in_transaction",
    );
    let initial = state(&mut pool, &mut world);
    assert_eq!(initial["stream"][0], 1);
    assert_eq!(initial["sql"][0], true);
    let start = Instant::now();
    let snap = pool.snapshot_multi_instance(&world);
    println!(
        "Snapshot {:?}, {} extensions",
        start.elapsed(),
        world.side_instances.len()
    );
    let mut child = pool.fork_multi_instance_world(&snap, 0);
    assert_eq!(state(&mut pool, &mut child), initial);
    exec(&mut pool, &mut child, "assert s.advance(False)==BATCH");
    let dirty = state(&mut pool, &mut child);
    assert_eq!(state(&mut pool, &mut world), initial);
    exec(&mut pool, &mut world, "assert 0<s.advance(True)<BATCH");
    let clean = state(&mut pool, &mut world);
    for key in ["frame", "forecast", "stream"] {
        assert_ne!(dirty[key], initial[key], "{key}");
        assert_eq!(dirty[key], clean[key], "{key}");
    }
    for key in ["model", "scale", "sql"] {
        assert_ne!(dirty[key], initial[key], "{key}");
        assert_ne!(clean[key], initial[key], "{key}");
        assert_ne!(clean[key], dirty[key], "{key}");
    }
    exec(&mut pool, &mut child, "s.db.execute('ROLLBACK TO crisis')");
    assert_eq!(state(&mut pool, &mut child)["sql"], initial["sql"]);
    for (code, expected) in [("s.advance(True)", &clean), ("s.advance(False)", &dirty)] {
        let start = Instant::now();
        pool.rewind_multi_instance(&mut child, &snap);
        println!("Rewind {:?}", start.elapsed());
        assert_eq!(state(&mut pool, &mut child), initial);
        exec(&mut pool, &mut child, code);
        assert_eq!(&state(&mut pool, &mut child), expected);
    }
    assert_eq!(state(&mut pool, &mut world), clean);
}

#[test]
#[ignore = "run with benchmarks/wlk/chrono_stream.py"]
fn measure_stream() -> Result<(), &'static str> {
    use crate::query_process_memory_bytes as memory;
    use sha2::{Digest, Sha256};

    let rewind = match std::env::var("UNIFIED_MODE").as_deref() {
        Ok("rebuild") => false,
        Ok("rewind") => true,
        _ => return Err("choose rebuild or rewind"),
    };
    let (start_phys, start_rss) = memory();
    let begin = Instant::now();
    let (mut pool, mut world) = initialized();
    exec(&mut pool, &mut world, "s=open_stream(13)");
    let snapshot = rewind.then(|| pool.snapshot_multi_instance(&world));
    let setup = begin.elapsed().as_nanos();
    let mut times = Vec::new();
    let mut digest = Sha256::new();
    for turn in 0..13 {
        let begin = Instant::now();
        if let Some(snap) = &snapshot {
            pool.rewind_multi_instance(&mut world, snap);
        } else {
            exec(
                &mut pool,
                &mut world,
                "s.db.close()\ndel s\ns=open_stream(13)",
            );
        }
        let action = if turn % 2 == 0 {
            "s.advance(True)"
        } else {
            "s.advance(False)"
        };
        exec(&mut pool, &mut world, action);
        times.push(begin.elapsed().as_nanos());
        let fingerprint = state(&mut pool, &mut world);
        assert_eq!(fingerprint["sql"][0], true);
        assert_eq!(fingerprint["stream"][0], 2);
        let fitted = fingerprint["sql"][1][2][1]
            .as_u64()
            .ok_or("missing record")?;
        if turn % 2 == 0 {
            assert!((1..500).contains(&fitted));
        } else {
            assert_eq!(fitted, 500);
        }
        digest.update(fingerprint.to_string());
    }
    let (live_phys, live_rss) = memory();
    let sha = format!("{:x}", digest.finalize());
    println!(
        "OMNI_RESULT [[{start_phys},{start_rss}],[{live_phys},{live_rss}],{setup},{times:?},\"{sha}\"]"
    );
    Ok(())
}
