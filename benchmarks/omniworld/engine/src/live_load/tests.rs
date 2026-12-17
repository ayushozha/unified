mod arrivals;

use super::*;
use crate::{
    PY_BRIDGE_SETUP, StepOut, query_process_memory_bytes as memory, test_world::python_world,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::sync::{Arc, mpsc};

fn setup() -> (ThreadWorldPool, PooledPythonWorld, PythonWorldSnapshot) {
    let (mut pool, mut world) = python_world();
    let (status, output) = pool.exec_python(&mut world, PY_BRIDGE_SETUP);
    assert_eq!(status, 0, "{output}");
    let base = pool.snapshot(&world);
    (pool, world, base)
}

#[test]
#[ignore = "requires the verified OmniWorld fixture"]
fn active_horizon() {
    let (mut pool, mut world, base) = setup();
    env_boot(&mut pool, &mut world, &base, 77777, false, HORIZON);
    let cycle = [0, 1, 4, 0, 2, 6, 0, 4];
    const BANKRUPTCY: usize = 23;
    for turn in 1..=BANKRUPTCY {
        let out = env_step(&mut pool, &mut world, cycle[turn % cycle.len()]);
        assert_eq!(out.done, turn == BANKRUPTCY);
    }
    let terminal = env_fingerprint(&mut pool, &mut world);
    for turn in BANKRUPTCY + 1..=TURNS {
        let out = env_step(&mut pool, &mut world, cycle[turn % cycle.len()]);
        assert!(out.done && out.bankrupt);
        assert_eq!(out.reward, 0.0);
    }
    assert_eq!(terminal, env_fingerprint(&mut pool, &mut world));
    let (points, ms, times) = replay(&mut pool, &mut world, &base);
    assert_eq!(points.len(), 5);
    assert!(points.windows(2).all(|w| w[0].1 != w[1].1));
    assert_eq!(times["n"], TURNS);
    println!(
        "Original terminated at {BANKRUPTCY}. Verified {TURNS} live turns in {ms:.3} ms, five matching checkpoints. {times}"
    );
}

#[cfg(target_os = "linux")]
fn backing() -> serde_json::Value {
    use std::{collections::BTreeMap, fs, os::unix::fs::MetadataExt};
    let mut files = BTreeMap::new();
    for entry in fs::read_dir("/proc/self/fd").expect("file descriptors") {
        let path = entry.expect("entry").path();
        let Ok(name) = fs::read_link(&path) else {
            continue;
        };
        if name
            .as_os_str()
            .as_encoded_bytes()
            .starts_with(b"/memfd:wasmer-snapshot ")
        {
            let info = fs::metadata(path).expect("live snapshot");
            files.insert((info.dev(), info.ino()), info.blocks() * 512);
        }
    }
    let rollup = fs::read_to_string("/proc/self/smaps_rollup").expect("process memory");
    let anon = rollup
        .lines()
        .find_map(|line| line.strip_prefix("Pss_Anon:"))
        .expect("anonymous PSS")
        .split_whitespace()
        .next()
        .expect("value")
        .parse::<u64>()
        .expect("kiB")
        * 1024;
    json!({"images":files.len(),"allocated":files.values().sum::<u64>(),"anonymous":anon})
}

const OFFSETS: [usize; 3] = [0, 3, 6];
const ROUNDS: usize = OFFSETS.len();
const LANES: usize = 8;
type Reference = ([StepOut; ROUNDS], String);

#[test]
#[ignore = "run with benchmarks/wlk/live_density.py"]
fn measure_density() {
    let workers: usize = std::env::var("UNIFIED_WORKERS")
        .expect("workers")
        .parse()
        .expect("count");
    let count: usize = std::env::var("UNIFIED_WORLDS")
        .expect("world count")
        .parse()
        .expect("count");
    assert!(
        matches!(workers, 1 | 2 | 4 | 8 | 16) && matches!(count, 32 | 256 | 1024 | 4096 | 8192)
    );
    let (mut master, mut world, base) = setup();
    env_boot(&mut master, &mut world, &base, 20261215, false, 1200);
    let snap = master.snapshot(&world);
    let reference: [Reference; LANES] = std::array::from_fn(|lane| {
        master.rewind(&mut world, &snap);
        let steps = std::array::from_fn(|round| {
            let step = env_step(&mut master, &mut world, (lane + OFFSETS[round]) % LANES);
            assert!(!step.done);
            assert_eq!((step.obs[15] * 1200.0).round() as usize, 1199 - round);
            step
        });
        let (fp, open) = env_fingerprint(&mut master, &mut world);
        assert!(open);
        (steps, fp)
    });
    let distinct: std::collections::BTreeSet<_> = reference.iter().map(|s| &s.1).collect();
    assert_eq!(distinct.len(), LANES);
    let lanes = count / workers;
    let rate = arrivals::rate();
    let mut results = Vec::new();
    let mut signals = Vec::new();
    for worker in 0..workers {
        let engine = master.dylink_cache.engine.clone();
        let module = master.module.clone();
        let snap = snap.clone();
        let expected = reference.clone();
        let (resume, wait) = mpsc::channel::<Instant>();
        let (ready, stage) = mpsc::channel::<()>();
        signals.push((resume, stage));
        results.push(std::thread::spawn(move || {
            let mut pool = ThreadWorldPool::new(&engine, &module);
            let mut world = pool.fork_world(&snap, 0);
            let mut slots = Vec::with_capacity(lanes);
            let mut times = Vec::with_capacity(lanes * ROUNDS);
            let schedule = rate
                .map(|r| arrivals::schedule(r, worker, workers, count * ROUNDS))
                .unwrap_or_default();
            let mut waits = Vec::with_capacity(schedule.len());
            // If a worker fails, its sender drops. The coordinator can then release all peers.
            let park = || {
                ready.send(()).expect("coordinator");
                wait.recv().expect("resume")
            };
            park();
            for lane in 0..lanes {
                let mut slot = snap.clone();
                slot.mem_snap = Arc::new(snap.mem_snap.fork_cow().expect("fork"));
                slot.kernel_snap.rng_state ^= (1 + worker * lanes + lane) as u64;
                slots.push(slot);
            }
            let origin = park();
            for (round, offset) in OFFSETS.into_iter().enumerate() {
                for (lane, slot) in slots.iter_mut().enumerate() {
                    let due = schedule.get(times.len()).map(|&offset| origin + offset);
                    let start = due.map_or_else(Instant::now, arrivals::wait_until);
                    pool.rewind(&mut world, slot);
                    let restored = Instant::now();
                    let step = env_step(&mut pool, &mut world, (lane + offset) % LANES);
                    let stepped = Instant::now();
                    *slot = pool.snapshot(&world);
                    let end = Instant::now();
                    times.push(
                        [
                            restored - start,
                            stepped - restored,
                            end - stepped,
                            end - start,
                        ]
                        .map(|d| d.as_nanos() as u64),
                    );
                    if let Some(due) = due {
                        waits.push((start - due).as_nanos() as u64);
                    }
                    assert_eq!(step, expected[lane % LANES].0[round]);
                }
                // There is no barrier between rounds in the arrival-rate run.
                if rate.is_none() || round + 1 == ROUNDS {
                    park();
                }
            }
            let mut verified = Vec::with_capacity(lanes);
            for (lane, slot) in slots.iter().enumerate() {
                pool.rewind(&mut world, slot);
                let (fp, open) = env_fingerprint(&mut pool, &mut world);
                assert!(open);
                assert_eq!(fp, expected[lane % LANES].1);
                verified.push(fp);
            }
            (times, waits, verified)
        }));
    }
    let wait_all = || {
        for (_, done) in &signals {
            done.recv().expect("worker failed");
        }
    };
    let start_all = |at: Instant| {
        for (go, _) in &signals {
            go.send(at).expect("worker ready");
        }
    };
    wait_all();
    #[cfg(target_os = "linux")]
    let mut images = vec![backing()];
    let before = memory();
    let begin = Instant::now();
    start_all(begin);
    wait_all();
    let fork_ns = begin.elapsed().as_nanos() as u64;
    let standby = memory();
    #[cfg(target_os = "linux")]
    images.push(backing());
    let mut wall_ns = Vec::new();
    let mut active = Vec::new();
    let windows = if rate.is_some() { 1 } else { ROUNDS };
    for _ in 0..windows {
        let start = Instant::now();
        start_all(start);
        wait_all();
        wall_ns.push(start.elapsed().as_nanos() as u64);
        active.push(memory());
        #[cfg(target_os = "linux")]
        images.push(backing());
    }
    start_all(Instant::now());
    let mut delays = Vec::new();
    let mut digest = Sha256::new();
    let mut all = Vec::new();
    for handle in results {
        let (times, waits, verified) = handle.join().expect("worker result");
        delays.extend(waits);
        all.extend(times);
        assert_eq!(verified.len(), lanes);
        for hash in verified {
            digest.update(hash.as_bytes());
        }
    }
    let released = memory();
    assert_eq!(all.len(), count * ROUNDS);
    let mut report = json!({
        "workers":workers, "worlds":count,"verified":all.len(),"sha256":format!("{:x}",digest.finalize()),
        "baseline":before,"standby":standby,"active":active,"released":released,
        "fork_ns":fork_ns, "wall_ns":wall_ns
    });
    #[cfg(target_os = "linux")]
    {
        images.push(backing());
        report["linux_backing"] = json!(images);
    }
    for (index, name) in ["restore", "step", "save", "complete"].iter().enumerate() {
        let samples: Vec<_> = all.iter().map(|row| row[index]).collect();
        let mut stats = benchmark_latency::nanoseconds(&samples).expect("durations");
        stats["mean"] = json!(samples.iter().sum::<u64>() as f64 / samples.len() as f64);
        report[*name] = stats;
    }
    if let Some(rate) = rate {
        report["arrivals"] = arrivals::report(rate, &delays, &all);
    }
    println!("LIVE_DENSITY {report}");
}
