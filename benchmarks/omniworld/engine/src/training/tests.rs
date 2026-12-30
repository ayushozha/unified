use super::*;
use crate::{
    EvalShiftMode, PY_BRIDGE_SETUP, TOTAL_PARAMS, env_fingerprint, evaluate_pure_policy_parallel,
    query_process_memory_bytes as memory, test_world::python_world,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fmt::Write, time::Instant};

const SEED: u64 = 101;
const PER_WORKER: usize = 125;

fn train_once(
    pool: &mut ThreadWorldPool,
    base: &PythonWorldSnapshot,
    branched_mode: bool,
    parameters: &mut Vec<Vec<f64>>,
) -> (Value, Vec<u128>) {
    let config = Rollout {
        run_seed: SEED,
        tid: 0,
        branched_mode,
        steps_per_worker: PER_WORKER,
    };
    let mut net = ActorCriticNet::new(SEED);
    let mut world = pool.fork_world(base, 0);
    let mut batches = Vec::new();
    let mut elapsed = Vec::new();
    let mut branches = 0;
    // Use the actual seed schedule on either side of the regime change.
    // Start from fresh weights, without running the preceding 15 checkpoints.
    for checkpoint in [16, 17] {
        let shifted = checkpoint > 16;
        let previous = net.params.clone();
        let begin = Instant::now();
        let batch = config.collect(pool, &mut world, base, &net, checkpoint, shifted);
        net.update_ppo_and_tree_grpo(&batch.samples, &batch.cf_nodes, 0.0028);
        elapsed.push(begin.elapsed().as_nanos());
        assert!(batch.env_steps >= PER_WORKER);
        assert_eq!(batch.env_steps, batch.all_actions.len());
        assert!(!batch.samples.is_empty());
        assert!(batch.rewinds > 0);
        if !branched_mode {
            assert!(batch.cf_nodes.is_empty());
            assert_eq!(batch.env_steps, batch.samples.len());
        }
        let mut actions = Sha256::new();
        for sample in &batch.samples {
            assert!(sample.act < ACT_DIM);
            assert!(sample.x.iter().all(|v| v.is_finite()));
            assert!(
                [sample.adv, sample.ret, sample.old_logp]
                    .into_iter()
                    .all(f64::is_finite)
            );
            actions.update([sample.act as u8]);
        }
        for node in &batch.cf_nodes {
            assert!(node.x.iter().chain(&node.q_vals).all(|q| q.is_finite()));
        }
        branches += batch.cf_nodes.len();
        assert_eq!(net.params.len(), TOTAL_PARAMS);
        assert!(
            net.params
                .iter()
                .chain(&net.m)
                .chain(&net.v)
                .all(|v| v.is_finite())
        );
        assert_ne!(net.params, previous);
        parameters.push(net.params.clone());
        let mut weights = Sha256::new();
        for w in &net.params {
            weights.update(w.to_le_bytes());
        }
        let (state, open) = env_fingerprint(pool, &mut world);
        assert!(open);
        batches.push(json!({"shifted":shifted,"steps":batch.env_steps,"samples":batch.samples.len(),
            "branches":batch.cf_nodes.len(),"rewinds":batch.rewinds,"actions":format!("{:x}",actions.finalize()),
            "all_actions":format!("{:x}",Sha256::digest(&batch.all_actions)),
            "weights":format!("{:x}",weights.finalize()),"state":state,"updates":net.step_t}));
    }
    assert_eq!(branches > 0, branched_mode);
    // Evaluate separately on unseen worlds, with the learned policy and no lookahead.
    let scores = evaluate_pure_policy_parallel(
        &net,
        &pool.dylink_cache.engine,
        &pool.module,
        base,
        &[90_000, 90_001],
        EvalShiftMode::MixedOod,
        60,
        false,
    );
    assert!(scores.mean_reward.is_finite() && scores.mean_equity.is_finite());
    assert!((0.0..=1.0).contains(&scores.survival_rate));
    (
        json!({"batches":batches, "held_out":[scores.mean_reward,scores.mean_equity,scores.survival_rate]}),
        elapsed,
    )
}

#[test]
fn empty_update_never_advances_the_optimizer() {
    let mut net = ActorCriticNet::new(SEED);
    let start = net.clone();
    net.update_ppo_and_tree_grpo(&[], &[], 0.0028);
    assert_eq!(net.params, start.params);
    assert_eq!(net.step_t, start.step_t);
    assert_eq!(net.m, start.m);
    assert_eq!(net.v, start.v);
}

#[test]
#[ignore = "run with the real CPython and SQLite fixture"]
fn guest_and_learner() {
    let (mut pool, mut master) = python_world();
    let (rc, output) = pool.exec_python(&mut master, PY_BRIDGE_SETUP);
    assert_eq!(rc, 0, "{output}");
    let base = pool.snapshot(&master);
    env_boot(&mut pool, &mut master, &base, SEED, false, 40);
    let initial = env_fingerprint(&mut pool, &mut master);
    assert!(initial.1);
    let parent = pool.snapshot(&master);
    let before = memory();
    let mut report = json!({});
    for (name, branched) in [("flat", false), ("branched", true)] {
        let mut values = Vec::new();
        let (trace, mut durations) = train_once(&mut pool, &base, branched, &mut values);
        let mut repeated = Vec::new();
        let (replay, repeat) = train_once(&mut pool, &base, branched, &mut repeated);
        assert_eq!(trace, replay);
        assert_eq!(values, repeated);
        // Small lines keep the serial console usable. Print only after both runs.
        for (index, parameters) in values.iter().enumerate() {
            for (part, chunk) in parameters.chunks(64).enumerate() {
                let mut encoded = String::with_capacity(chunk.len() * 16);
                for value in chunk {
                    write!(&mut encoded, "{:016x}", value.to_bits()).unwrap();
                }
                println!("WEIGHTS {name} {index} {part} {encoded}");
            }
        }
        durations.extend(repeat);
        assert!(durations.iter().all(|t| *t > 0));
        pool.rewind(&mut master, &parent);
        assert_eq!(initial, env_fingerprint(&mut pool, &mut master));
        report[name] = json!({"trace":trace,"batch_ns":durations,"memory_bytes":memory()});
    }
    report["parent"] = json!(initial.0);
    report["start_bytes"] = json!(before);
    report["os"] = json!(std::env::consts::OS);
    report["arch"] = json!(std::env::consts::ARCH);
    println!("LEARNER {report}");
}
