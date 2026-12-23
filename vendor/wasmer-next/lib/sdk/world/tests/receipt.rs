//! Receipts for real rollouts of a small seeded environment.
#![cfg(feature = "receipts")]

use sha2::{Digest, Sha256};
use wasmer_world::receipt::{
    PublicKey, Receipt, ReceiptError, SigningKey, verify, verify_transcript,
};
use wasmer_world::{Limits, Program, Step};
use wlk_rollout_receipt::Error;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

const GRID: &str = include_str!("fixtures/gridworld.wat");
const SEED: u64 = 7;

struct Recorded {
    envelope: Vec<u8>,
    receipt: Receipt,
    actions: Vec<i32>,
    observation: i32,
    steps: Vec<(i32, Step)>,
}

/// Throwaway keys from the operating system, held in memory only.
fn key() -> Result<SigningKey> {
    let mut seed = [0; 32];
    std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, &mut seed)?;
    Ok(SigningKey::from_seed(&seed)?)
}

fn grid() -> Result<Program> {
    Ok(Program::compile(GRID, Limits::default())?)
}

/// Walk right and down until the episode ends.
fn record(program: &Program, seed: u64, key: &SigningKey) -> Result<Recorded> {
    let (mut rollout, observation) = program.rollout(seed)?;
    let mut steps = Vec::new();
    loop {
        let action = 1 + (steps.len() % 2) as i32;
        let step = rollout.step(action)?;
        steps.push((action, step));
        if step.terminated || step.truncated {
            break;
        }
    }
    let receipt = rollout.finish();
    Ok(Recorded {
        envelope: receipt.sign(key),
        receipt,
        actions: steps.iter().map(|(action, _)| *action).collect(),
        observation,
        steps,
    })
}

/// Expect a refusal that names `field`.
fn refused(result: std::result::Result<Receipt, ReceiptError>, field: &str) {
    assert!(
        matches!(result, Err(ReceiptError::Receipt(Error::Mismatch(f))) if f == field),
        "expected a {field} mismatch, got {result:?}"
    );
}

#[test]
fn a_real_rollout_verifies_at_every_level() -> Result {
    let (program, key) = (grid()?, key()?);
    let run = record(&program, SEED, &key)?;
    let public = key.public_key();
    assert!(run.steps.len() > 5);

    let claim = verify(&run.envelope, &public)?;
    assert_eq!(claim.seed, SEED);
    assert_eq!(claim.steps, run.steps.len() as u64);
    let total = run.steps.iter().fold(0.0, |sum, (_, s)| sum + s.reward);
    assert_eq!(claim.reward.to_bits(), f64::to_bits(total));
    assert!(claim.fuel > claim.steps);
    assert!(claim.terminated);

    verify_transcript(&run.envelope, &public, run.observation, &run.steps)?;
    // A separate compilation stands in for the third party.
    grid()?.verify_receipt(&run.envelope, &public, SEED, &run.actions)?;
    Ok(())
}

#[test]
fn two_runs_give_identical_bytes() -> Result {
    let key = key()?;
    let first = record(&grid()?, SEED, &key)?.envelope;
    assert_eq!(first, record(&grid()?, SEED, &key)?.envelope);
    let program = grid()?;
    let other_thread = std::thread::scope(|scope| {
        scope
            .spawn(|| record(&program, SEED, &key).map(|r| r.envelope).ok())
            .join()
    });
    assert_eq!(Some(first), other_thread.expect("worker finished"));
    Ok(())
}

#[test]
fn the_module_digest_is_the_file_digest() -> Result {
    let wasm = wat::parse_str(GRID)?;
    let (rollout, _) = Program::compile(&wasm, Limits::default())?.rollout(SEED)?;
    let expected: [u8; 32] = Sha256::digest(&wasm).into();
    assert_eq!(rollout.finish().environment.module, expected);
    Ok(())
}

#[test]
fn rerunning_with_other_inputs_is_refused() -> Result {
    let (program, key) = (grid()?, key()?);
    let run = record(&program, SEED, &key)?;
    let public = key.public_key();
    let check = |program: &Program, seed, actions: &[i32]| {
        program.verify_receipt(&run.envelope, &public, seed, actions)
    };

    // One constant differs: a kinder step reward.
    let edited = GRID.replace("f64.const -0.01", "f64.const -0.001");
    assert_ne!(edited, GRID);
    let edited = Program::compile(edited, Limits::default())?;
    refused(check(&edited, SEED, &run.actions), "module");
    for (limits, field) in [
        (
            Limits {
                fuel: 999_999,
                ..Limits::default()
            },
            "fuel limit",
        ),
        (
            Limits {
                pages: 255,
                ..Limits::default()
            },
            "memory limit",
        ),
    ] {
        refused(
            check(&Program::compile(GRID, limits)?, SEED, &run.actions),
            field,
        );
    }
    refused(check(&program, SEED + 1, &run.actions), "seed");

    let mut short = run.actions.clone();
    short.pop();
    refused(check(&program, SEED, &short), "steps");
    let mut changed = run.actions.clone();
    changed[0] = 3;
    let result = check(&program, SEED, &changed);
    assert!(result.is_err(), "accepted another action: {result:?}");
    let mut swapped = run.actions.clone();
    swapped.swap(0, 1);
    let result = check(&program, SEED, &swapped);
    assert!(result.is_err(), "accepted reordered actions: {result:?}");
    Ok(())
}

/// A dishonest signer: the key is trusted and the signature is valid.
#[test]
fn a_signed_lie_is_caught_by_running_the_rollout() -> Result {
    let (program, key) = (grid()?, key()?);
    let run = record(&program, SEED, &key)?;
    type Edit = fn(&mut Receipt);
    let lies: [(&str, Edit); 8] = [
        ("module", |r| r.environment.module[0] ^= 1),
        ("verifier", |r| r.environment.verifier[0] ^= 1),
        ("engine", |r| r.environment.engine.push('x')),
        ("chain", |r| r.chain[31] ^= 1),
        ("fuel", |r| r.fuel -= 1),
        ("reward", |r| {
            r.reward = f64::from_bits(r.reward.to_bits() ^ 1)
        }),
        ("end flags", |r| r.truncated = true),
        ("final state", |r| r.final_state[0] ^= 1),
    ];
    for (field, edit) in lies {
        let mut lie = run.receipt.clone();
        edit(&mut lie);
        let envelope = lie.sign(&key);
        verify(&envelope, &key.public_key())?;
        refused(
            program.verify_receipt(&envelope, &key.public_key(), SEED, &run.actions),
            field,
        );
    }
    Ok(())
}

#[test]
fn a_changed_transcript_is_refused() -> Result {
    let key = key()?;
    let run = record(&grid()?, SEED, &key)?;
    let check = |first, steps: &[(i32, Step)]| {
        verify_transcript(&run.envelope, &key.public_key(), first, steps)
    };
    type Edit = fn(&mut Vec<(i32, Step)>);
    let edits: [Edit; 7] = [
        |s| s[2].0 = 0,
        |s| s[2].1.observation += 1,
        |s| s[2].1.reward = 0.0,
        |s| s.swap(1, 2),
        |s| s.truncate(3),
        |s| s.clear(),
        |s| s.push(s[0]),
    ];
    for (i, edit) in edits.into_iter().enumerate() {
        let mut steps = run.steps.clone();
        edit(&mut steps);
        assert!(check(run.observation, &steps).is_err(), "accepted edit {i}");
    }
    assert!(check(run.observation + 1, &run.steps).is_err());
    check(run.observation, &run.steps)?;
    Ok(())
}

#[test]
fn a_failed_step_leaves_no_trace() -> Result {
    let (program, key) = (grid()?, key()?);
    let run = record(&program, SEED, &key)?;
    let (mut rollout, _) = program.rollout(SEED)?;
    for (i, &action) in run.actions.iter().enumerate() {
        if i == 2 {
            assert!(matches!(rollout.step(9), Err(ReceiptError::World(_))));
        }
        rollout.step(action)?;
    }
    assert!(rollout.step(1).is_err(), "the episode has ended");
    assert_eq!(rollout.finish().sign(&key), run.envelope);
    Ok(())
}

#[test]
fn an_early_stop_is_visible() -> Result {
    let (program, key) = (grid()?, key()?);
    let (mut rollout, _) = program.rollout(SEED)?;
    rollout.step(1)?;
    let envelope = rollout.finish().sign(&key);
    let claim = program.verify_receipt(&envelope, &key.public_key(), SEED, &[1])?;
    assert!(!claim.terminated && !claim.truncated);
    Ok(())
}

#[test]
fn another_key_is_refused() -> Result {
    let program = grid()?;
    let run = record(&program, SEED, &key()?)?;
    let stranger: PublicKey = key()?.public_key();
    assert!(matches!(
        program.verify_receipt(&run.envelope, &stranger, SEED, &run.actions),
        Err(ReceiptError::Receipt(Error::Signature))
    ));
    Ok(())
}
