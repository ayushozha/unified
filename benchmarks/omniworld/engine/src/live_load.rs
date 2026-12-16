//! Timed workload for the two long-horizon reports.
use super::{
    PooledPythonWorld, PythonWorldSnapshot, ThreadWorldPool, env_boot, env_fingerprint, env_step,
};
use std::time::Instant;

const HORIZON: usize = 1050;
const TURNS: usize = 1000;

// Use the same normalized observation a policy gets. Keep a reserve for repair turns,
// renew expiring supplier hedges and switch to premium service when stock is high.
fn action(obs: &[f64; 16]) -> usize {
    let supply = obs[5] * 60.0 + obs[6] * 40.0 - obs[7] * 50.0;
    if obs[11] > 0.0 {
        4
    } else if obs[9] == 0.0 {
        1
    } else if supply < 20.0 {
        0
    } else if supply < 32.0 {
        7
    } else {
        2
    }
}

pub(super) fn replay(
    pool: &mut ThreadWorldPool,
    world: &mut PooledPythonWorld,
    base: &PythonWorldSnapshot,
) -> (Vec<(usize, String)>, f64, serde_json::Value) {
    let (_, initial) = env_boot(pool, world, base, 77777, false, HORIZON);
    let start = pool.snapshot(world);
    let mut samples = Vec::with_capacity(TURNS);
    let mut run = |measure: bool| {
        let mut obs = initial;
        let mut fingerprints = Vec::with_capacity(5);
        if !measure {
            pool.rewind(world, &start);
        }
        let begin = Instant::now();
        for turn in 1..=TURNS {
            let then = Instant::now();
            let next = env_step(pool, world, action(&obs));
            if measure {
                samples.push(then.elapsed().as_nanos() as u64);
            }
            assert!(!next.done, "early termination at turn {turn}");
            obs = next.obs;
            assert_eq!(
                (obs[15] * HORIZON as f64).round() as usize,
                HORIZON - turn,
                "stall at turn {turn}"
            );
            if matches!(turn, 100 | 250 | 500 | 750 | TURNS) {
                let (fp, open) = env_fingerprint(pool, world);
                assert!(open, "missing transaction at turn {turn}");
                fingerprints.push((turn, fp));
            }
        }
        (fingerprints, begin.elapsed().as_secs_f64() * 1000.0)
    };
    let (first, ms) = run(true);
    assert_eq!(first, run(false).0, "checkpoint replay diverged");
    (
        first,
        ms,
        benchmark_latency::nanoseconds(&samples).expect("turn samples"),
    )
}

#[cfg(test)]
mod tests;
