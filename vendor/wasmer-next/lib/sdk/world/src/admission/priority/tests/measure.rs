use super::{EPISODE, Normal, Urgent, deadline, wait_for};
use crate::{Error, Pool, PoolAdmission, World, admission::memory_counters};
use sha2::{Digest, Sha256};
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[test]
#[ignore = "run with benchmarks/wlk/priority_batches.py"]
fn queued_steps() -> Result<(), Error> {
    const POOLS: usize = 3;
    const LANES: usize = 32;
    const ROUNDS: usize = 501;
    let prioritized = std::env::var_os("WORLD_URGENT").is_some();
    let start = memory_counters()?;
    let setup = Instant::now();
    let world = World::create(EPISODE)?;
    let guard = PoolAdmission::with_priority(LANES, None, POOLS, 2)?;
    let mut pools = (0..POOLS)
        .map(|_| Pool::with_admission(&world, LANES, Some(1), guard.clone()))
        .collect::<Result<Vec<_>, _>>()?;
    let mut times = Vec::with_capacity(ROUNDS);
    let mut normal = Vec::with_capacity(ROUNDS * 2);
    let mut digest = Sha256::new();
    thread::scope(|scope| -> Result<(), Error> {
        let mut callers = Vec::new();
        for (id, pool) in pools.iter_mut().enumerate() {
            let (tx, rx) = mpsc::sync_channel::<()>(0);
            let (reply, results) = mpsc::channel();
            let priority = if prioritized && id == POOLS - 1 {
                Urgent
            } else {
                Normal
            };
            scope.spawn(move || {
                let actions = [id as i32 + 4; LANES];
                while rx.recv().is_ok() {
                    let timer = Instant::now();
                    let steps = pool.step_batch_queued(&actions, priority, deadline());
                    let ns = timer.elapsed().as_nanos();
                    if reply.send((ns, steps)).is_err() {
                        break;
                    }
                }
            });
            callers.push((tx, results));
        }
        let setup_ns = setup.elapsed().as_nanos();
        let mut begin = Instant::now();
        for round in 1..=ROUNDS {
            if round == 2 {
                begin = Instant::now();
            }
            // Occupy the shared allocation so all three arrival positions
            // are reproducible, even if the OS schedules the callers unevenly.
            let held = guard.reserve(LANES)?;
            for (index, (tx, _)) in callers.iter().enumerate() {
                tx.send(()).expect("caller is alive");
                wait_for(&guard, index + 1);
            }
            drop(held);
            for (index, (_, rx)) in callers.iter().enumerate() {
                let (ns, steps) = rx
                    .recv_timeout(Duration::from_secs(15))
                    .expect("caller completed");
                if index == POOLS - 1 {
                    times.push(ns);
                } else if round > 1 {
                    normal.push(ns);
                }
                let steps = steps?;
                assert_eq!(steps.len(), LANES);
                for step in steps {
                    let action = index as i32 + 4;
                    assert_eq!(step.observation, round as i32 * action);
                    assert_eq!(step.reward, f64::from(action));
                    assert_eq!(step.number, round as u64);
                    assert!(!step.terminated && !step.truncated);
                    digest.update(step.observation.to_le_bytes());
                }
            }
            assert_eq!((guard.waiting(), guard.outstanding()), (0, 0));
        }
        let elapsed_ns = begin.elapsed().as_nanos();
        let live = memory_counters()?;
        let sha256: [u8; 32] = digest.finalize().into();
        let cold = times[0];
        let warm = &times[1..];
        println!(
            r#"WLK_RESULT {{"prioritized":{prioritized},"setup_ns":{setup_ns},"cold":{cold},"warm":{warm:?},"normal":{normal:?},"elapsed_ns":{elapsed_ns},"start":{start:?},"live":{live:?},"sha256":{sha256:?}}}"#
        );
        Ok(())
    })
}
