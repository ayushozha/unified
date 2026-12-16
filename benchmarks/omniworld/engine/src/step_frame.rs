//! Synchronous OmniWorld step records. The guest owns the ring and snapshots it with the world.
use crate::{PooledPythonWorld, StepOut, ThreadWorldPool};
use std::ffi::CStr;
use wasmer_engine::RuntimeError;

const FRAME_LEN: usize = 1 + 18 * size_of::<f64>();

pub(super) fn request(
    pool: &mut ThreadWorldPool,
    world: &mut PooledPythonWorld,
    operation: &CStr,
    value: u8,
) -> Result<StepOut, RuntimeError> {
    let mut frame = [0; FRAME_LEN];
    let len = pool.call_bytes(world, operation, &[value], &mut frame)?;
    decode(&frame[..len])
}

fn decode(frame: &[u8]) -> Result<StepOut, RuntimeError> {
    if frame.len() != FRAME_LEN || frame[0] & !7 != 0 {
        return Err(RuntimeError::new("invalid step record"));
    }
    let (fields, _) = frame[1..].as_chunks::<8>();
    let mut numbers = [0.0; 18];
    for (out, raw) in numbers.iter_mut().zip(fields) {
        *out = f64::from_le_bytes(*raw);
        if !out.is_finite() {
            return Err(RuntimeError::new("non-finite step result"));
        }
    }
    let [reward, equity, obs @ ..] = numbers;
    Ok(StepOut {
        reward,
        equity,
        obs,
        done: frame[0] & 1 != 0,
        bankrupt: frame[0] & 2 != 0,
        crisis: frame[0] & 4 != 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        PY_BRIDGE_SETUP, env_boot, env_fingerprint, env_step, env_step_text,
        test_world::python_world,
    };

    #[test]
    fn reject_invalid_records() {
        assert!(decode(&[]).is_err());
        assert!(decode(&[0; FRAME_LEN - 1]).is_err());
        assert!(decode(&[0; FRAME_LEN + 1]).is_err());
        let mut record = [0; FRAME_LEN];
        record[0] = 8;
        assert!(decode(&record).is_err());
        record[0] = 0;
        record[1..9].copy_from_slice(&f64::NAN.to_le_bytes());
        assert!(decode(&record).is_err());
        record[1..9].copy_from_slice(&f64::INFINITY.to_le_bytes());
        assert!(decode(&record).is_err());
    }

    fn initialized() -> (ThreadWorldPool, PooledPythonWorld) {
        let (mut pool, mut world) = python_world();
        let (rc, log) = pool.exec_python(&mut world, PY_BRIDGE_SETUP);
        assert_eq!(rc, 0, "{log}");
        (pool, world)
    }

    #[test]
    #[ignore = "requires the pinned OmniWorld CPython image"]
    fn records_follow_snapshots() {
        let (mut pool, mut world) = initialized();
        let base = pool.snapshot(&world);
        env_boot(&mut pool, &mut world, &base, 20261215, false, 18);
        let initial = pool.snapshot(&world);
        let mut reference = pool.try_fork_world(&initial, 0).unwrap();
        let mut history = Vec::new();
        for step in 0..12 {
            let action = step * 3 + 1;
            let out = env_step(&mut pool, &mut world, action);
            assert_eq!(out, env_step_text(&mut pool, &mut reference, action));
            history.push(out);
        }
        let state = env_fingerprint(&mut pool, &mut world);
        assert!(state.1);
        assert_eq!(state, env_fingerprint(&mut pool, &mut reference));
        let checkpoint = pool.snapshot(&world);
        let mut sibling = pool.try_fork_world(&checkpoint, 0).unwrap();
        for age in 0..8 {
            assert_eq!(
                request(&mut pool, &mut sibling, c"_read_step", age).unwrap(),
                history[11 - age as usize]
            );
        }
        assert!(request(&mut pool, &mut sibling, c"_read_step", 8).is_err());
        assert_eq!(state, env_fingerprint(&mut pool, &mut sibling));
        for step in 12..21 {
            let action = step * 3 + 1;
            let out = env_step(&mut pool, &mut world, action);
            assert_eq!(out, env_step_text(&mut pool, &mut reference, action));
            if step >= 17 {
                assert!(out.done);
            }
        }
        assert_eq!(
            env_fingerprint(&mut pool, &mut world),
            env_fingerprint(&mut pool, &mut reference)
        );
        assert_eq!(state, env_fingerprint(&mut pool, &mut sibling));
        pool.rewind(&mut world, &checkpoint);
        assert_eq!(
            request(&mut pool, &mut world, c"_read_step", 0).unwrap(),
            history[11]
        );
        assert_eq!(state, env_fingerprint(&mut pool, &mut world));
        env_boot(&mut pool, &mut world, &base, 20261215, true, 12);
        assert!(request(&mut pool, &mut world, c"_read_step", 0).is_err());
    }
    #[test]
    #[ignore = "run via benchmarks/wlk/omni_steps.py"]
    fn measure_steps() {
        use crate::query_process_memory_bytes as memory;
        use sha2::{Digest, Sha256};
        use std::time::Instant;
        let run = match std::env::var("UNIFIED_MODE").as_deref() {
            Ok("text") => env_step_text,
            Ok("record") => env_step,
            _ => panic!("missing measurement mode"),
        };
        let (start_phys, start_rss) = memory();
        let begin = Instant::now();
        let (mut pool, mut world) = initialized();
        let base = pool.snapshot(&world);
        let mut digest = Sha256::new();
        let mut times = Vec::new();
        let mut setup = begin.elapsed().as_nanos();
        for episode in 0..8 {
            let begin = Instant::now();
            env_boot(
                &mut pool,
                &mut world,
                &base,
                20261215 + episode,
                episode % 2 != 0,
                32,
            );
            setup += begin.elapsed().as_nanos();
            for i in 0..32 {
                let action = (i * 3 + episode as usize + 1) % crate::ACT_DIM;
                let begin = Instant::now();
                let step = run(&mut pool, &mut world, action);
                times.push(begin.elapsed().as_nanos());
                digest.update([step.done as u8, step.bankrupt as u8, step.crisis as u8]);
                for value in [step.reward, step.equity].into_iter().chain(step.obs) {
                    digest.update(value.to_le_bytes());
                }
                if i == 31 {
                    assert!(step.done);
                }
            }
            let (fp, transaction) = env_fingerprint(&mut pool, &mut world);
            digest.update(fp);
            digest.update([transaction as u8]);
        }
        let (live_phys, live_rss) = memory();
        let sha = format!("{:x}", digest.finalize());
        println!(
            "OMNI_RESULT [[{start_phys},{start_rss}],[{live_phys},{live_rss}],{setup},{times:?},\"{sha}\"]"
        );
    }
}
