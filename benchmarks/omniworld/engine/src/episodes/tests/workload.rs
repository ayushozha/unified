use super::super::*;
use crate::{PY_BRIDGE_SETUP, query_process_memory_bytes as memory, test_world::python_world};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{sync::Mutex, time::Instant};

fn with_policy(run: impl FnOnce(Policy<'_>)) {
    let (mut pool, mut world) = python_world();
    let (rc, log) = pool.exec_python(&mut world, PY_BRIDGE_SETUP);
    assert_eq!(rc, 0, "{log}");
    let base = pool.snapshot(&world);
    let net = ActorCriticNet::new(17);
    run(Policy {
        net: &net,
        engine: &pool.dylink_cache.engine,
        module: &pool.module,
        base: &base,
        horizon: 40,
        shift: EvalShiftMode::MixedOod,
        guard: true,
    });
}

#[test]
#[ignore = "requires the pinned CPython and SQLite fixture"]
fn serial_and_parallel_match() {
    with_policy(|mut policy| {
        let seeds = [
            11, 12, 14, 11, 13, 17, 18, 14, 12, 19, 20, 17, 36, 37, 101, 41, 43, 44, 49,
        ];
        for guard in [false, true] {
            policy.guard = guard;
            let mut worker = policy.worker();
            let independent: Vec<_> = seeds
                .iter()
                .map(|&s| policy.episode(&mut worker, s))
                .collect();
            assert_eq!(independent[0], independent[3]);
            let expected = reduce(&independent, seeds.len().div_ceil(WORKERS));
            let parallel = policy.evaluate(&seeds);
            assert_eq!(
                expected.mean_reward.to_bits(),
                parallel.mean_reward.to_bits()
            );
            assert_eq!(
                expected.mean_equity.to_bits(),
                parallel.mean_equity.to_bits()
            );
            assert_eq!(expected.survival_rate, parallel.survival_rate);
        }
    });
}

#[test]
#[ignore = "run with benchmarks/wlk/episode_scheduling.py"]
fn timed() {
    const COUNT: usize = 128;
    const THREADS: usize = 8;
    const WIDTH: usize = COUNT / THREADS;
    let balance = std::env::var_os("UNIFIED_STEAL").is_some();
    let skew = std::env::var_os("UNIFIED_SKEW").is_some();
    let start = memory();
    let process = Instant::now();
    with_policy(|policy| {
        let setup = process.elapsed().as_nanos();
        let samples = Mutex::new(Vec::new());
        let before = Instant::now();
        let visits = distribute(
            COUNT,
            WIDTH,
            balance,
            |id| (id, policy.worker()),
            |(id, worker), idx| {
                let arrived = before.elapsed();
                let job = Policy {
                    horizon: if !skew {
                        40
                    } else if idx < COUNT / 4 {
                        60
                    } else {
                        6
                    },
                    ..policy
                };
                let outcome = job.episode(worker, 90_000 + idx as u64);
                let end = before.elapsed();
                if idx % WIDTH == WIDTH - 1 {
                    samples.lock().expect("samples").push(memory());
                }
                (*id, outcome, arrived.as_nanos(), end.as_nanos())
            },
        );
        let elapsed = before.elapsed().as_nanos();
        let released = memory();
        let mut counts = [0usize; THREADS];
        let mut stolen = 0;
        let mut digest = Sha256::new();
        let mut queue = Vec::new();
        let mut service = Vec::new();
        let mut total = Vec::new();
        for (idx, (owner, row, waiting, complete)) in visits.into_iter().enumerate() {
            counts[owner] += 1;
            stolen += usize::from(owner != idx / WIDTH);
            digest.update(row.reward.to_le_bytes());
            digest.update(row.equity.to_le_bytes());
            digest.update([row.survived as u8]);
            queue.push(waiting);
            service.push(complete - waiting);
            total.push(complete);
        }
        let report = json!({"start":start,"setup_ns":setup,"samples":samples.into_inner().expect("measurements"),
            "released":released,"counts":counts,"stolen":stolen,"queue":queue,"service":service,
            "total":total,"elapsed_ns":elapsed,"sha256":format!("{:x}",digest.finalize())});
        println!("SCHEDULED {report}");
    });
}
