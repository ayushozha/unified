//! Use the production Python byte-call path for numerical ChronoLab actions.
use super::{PooledPythonWorld, ThreadWorldPool, exec};
use crate::query_process_memory_bytes as memory;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::time::Instant;

const FEATURES: usize = 32;
pub(super) const RECORD: usize =
    2 + size_of::<i64>() + size_of::<f64>() + FEATURES * size_of::<f32>();
pub(super) const ACTIONS: usize = 12;
pub(super) const STEPS: usize = 2 * ACTIONS;

fn setup() -> (ThreadWorldPool, PooledPythonWorld) {
    let (mut pool, mut world) = crate::test_world::with_wheels(Some("chronolab-wheels"));
    exec(
        &mut pool,
        &mut world,
        &format!(
            "import json\nfrom chronolab_env import ChronoLab,ACTIONS\nassert len(ACTIONS)=={ACTIONS}\nenv=ChronoLab(17,horizon={STEPS},defect_shift=700)\n_transition=env.step_bytes"
        ),
    );
    (pool, world)
}

fn frame(pool: &mut ThreadWorldPool, world: &mut PooledPythonWorld, action: u8) -> [u8; RECORD] {
    let mut buf = [0; RECORD];
    let n = pool
        .call_bytes(world, c"_transition", &[action], &mut buf)
        .expect("transition bytes");
    assert_eq!(n, buf.len());
    assert_eq!(buf[0] & !7, 0);
    assert!(buf[0] & 3 != 3);
    assert!((1..=STEPS as u8).contains(&buf[1]));
    let (numbers, extra) = buf[18..].as_chunks::<4>();
    assert!(extra.is_empty() && numbers.iter().all(|v| f32::from_le_bytes(*v).is_finite()));
    let reward = f64::from_le_bytes(buf[10..18].try_into().expect("reward bytes"));
    assert!(reward.is_finite());
    buf
}

fn json_step(
    pool: &mut ThreadWorldPool,
    world: &mut PooledPythonWorld,
    action: u8,
) -> [u8; RECORD] {
    let out = exec(
        pool,
        world,
        &format!("print(json.dumps(env.step({action}),allow_nan=False),flush=True)"),
    );
    let step: Value = serde_json::from_str(&out).expect("valid transition");
    let info = &step[4];
    let mut buf = [0; RECORD];
    buf[0] = u8::from(step[2].as_bool().expect("terminated"))
        | (u8::from(step[3].as_bool().expect("truncated")) << 1)
        | (u8::from(info["applied"].as_bool().expect("applied")) << 2);
    buf[1] = u8::try_from(info["turn"].as_u64().expect("turn")).expect("bounded turn");
    buf[2..10].copy_from_slice(&info["equity_cents"].as_i64().expect("equity").to_le_bytes());
    // The text path may round a decimal by one ULP. Restore the cent-denominated value.
    let reward = (step[1].as_f64().expect("reward") * 100.0).round() / 100.0;
    buf[10..18].copy_from_slice(&reward.to_le_bytes());
    let obs = step[0].as_array().expect("observation");
    assert_eq!(obs.len(), FEATURES);
    for (dest, value) in buf[18..].as_chunks_mut::<4>().0.iter_mut().zip(obs) {
        dest.copy_from_slice(&(value.as_f64().expect("float") as f32).to_le_bytes());
    }
    buf
}

#[test]
#[ignore = "requires the fitted ChronoLab image"]
fn active_trajectory() {
    let (mut pool, mut world) = setup();
    let root = pool.snapshot_multi_instance(&world);
    let observed: Vec<_> = (0..STEPS)
        .map(|t| json_step(&mut pool, &mut world, (t % ACTIONS) as u8))
        .collect();
    let final_state = exec(
        &mut pool,
        &mut world,
        "print(json.dumps(env.stream.fingerprint(),sort_keys=True),flush=True)",
    );
    pool.rewind_multi_instance(&mut world, &root);
    assert!(
        pool.call_bytes(&mut world, c"_transition", &[255], &mut [0; RECORD])
            .is_err()
    );
    for (t, record) in observed.iter().enumerate() {
        assert_eq!(
            &frame(&mut pool, &mut world, (t % ACTIONS) as u8),
            record,
            "turn {}",
            t + 1
        );
        assert_eq!(record[0] & 3, if t + 1 == STEPS { 2 } else { 0 });
    }
    assert!(
        pool.call_bytes(&mut world, c"_transition", &[0], &mut [0; RECORD])
            .is_err()
    );
    assert_eq!(
        exec(
            &mut pool,
            &mut world,
            "print(json.dumps(env.stream.fingerprint(),sort_keys=True),flush=True)"
        ),
        final_state
    );
}

#[test]
#[ignore = "run with benchmarks/wlk/chrono_actions.py"]
fn measure_actions() -> Result<(), &'static str> {
    let start = memory();
    let timer = Instant::now();
    let (mut pool, mut world) = setup();
    let setup_ns = timer.elapsed().as_nanos();
    let operation = match std::env::var("UNIFIED_MODE").as_deref() {
        Ok("json") => json_step,
        Ok("frame") => frame,
        _ => return Err("choose json or frame"),
    };
    let mut samples = Vec::with_capacity(STEPS);
    let mut digest = Sha256::new();
    for i in 0..STEPS {
        let timer = Instant::now();
        let data = operation(&mut pool, &mut world, (i % ACTIONS) as u8);
        samples.push(timer.elapsed().as_nanos());
        assert_eq!(usize::from(data[1]), i + 1);
        assert_eq!(data[0] & 3, if i + 1 == STEPS { 2 } else { 0 });
        digest.update(data);
    }
    digest.update(exec(&mut pool,&mut world,"print(json.dumps([env.stream.fingerprint(),env.book.snapshot()],sort_keys=True),flush=True)"));
    let sha = format!("{:x}", digest.finalize());
    println!(
        "OMNI_RESULT {}",
        serde_json::json!([start, memory(), setup_ns, samples, sha])
    );
    Ok(())
}
