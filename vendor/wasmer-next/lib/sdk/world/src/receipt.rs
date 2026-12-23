//! Record a rollout as it runs, and check a receipt by running it again.
//!
//! ```
//! use wasmer_world::receipt::{SigningKey, verify};
//! use wasmer_world::{Limits, Program};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let source = include_str!("../tests/fixtures/gridworld.wat");
//! # let private = [7; 32]; // Load a real key from your own key store.
//! let key = SigningKey::from_seed(&private)?;
//! let program = Program::compile(source, Limits::default())?;
//! let (mut rollout, _observation) = program.rollout(7)?;
//! rollout.step(1)?;
//! rollout.step(2)?;
//! let envelope = rollout.finish().sign(&key);
//!
//! // Who signed it, without running anything.
//! let claim = verify(&envelope, &key.public_key())?;
//! assert_eq!(claim.steps, 2);
//! // Whether it is true, from the seed and actions alone.
//! program.verify_receipt(&envelope, &key.public_key(), 7, &[1, 2])?;
//! # Ok(())
//! # }
//! ```

use super::{AgentBudget, Error, Program, Step, World};
use wasmer::{compute_slot_memory_group_digest, compute_world_state_digest};
use wlk_rollout_receipt::{self as receipt, Chain, Environment};
pub use wlk_rollout_receipt::{PublicKey, Receipt, SigningKey, verify};

/// Why a receipt could not be produced or was not accepted.
#[derive(Debug, thiserror::Error)]
pub enum ReceiptError {
    #[error(transparent)]
    World(#[from] Error),
    #[error(transparent)]
    Receipt(#[from] receipt::Error),
}

/// One episode of a fresh world, recorded from its seeded reset.
///
/// A step that fails changes neither the world nor the record.
pub struct Rollout {
    world: World,
    meter: AgentBudget,
    chain: Chain,
    fuel: u64,
}

fn link<'a>(action: &'a [u8; 4], observation: &'a [u8; 4], step: &Step) -> receipt::Step<'a> {
    receipt::Step {
        action,
        observation,
        reward: step.reward,
        terminated: step.terminated,
        truncated: step.truncated,
    }
}

impl Program {
    fn environment(&self) -> Result<Environment, Error> {
        let runtime = &self.0;
        let module = runtime
            .module
            .info()
            .hash
            .and_then(|hash| hash.as_bytes().try_into().ok())
            .ok_or_else(|| Error::State("module has no digest".into()))?;
        Ok(Environment {
            module,
            // The module's own step function computes the reward.
            verifier: module,
            engine: format!(
                "{} {} {}",
                env!("CARGO_PKG_NAME"),
                env!("CARGO_PKG_VERSION"),
                runtime.engine.deterministic_id()
            ),
            memory_pages: runtime.limits.pages,
            fuel_per_call: runtime.limits.fuel,
        })
    }

    /// Reset a fresh world with `seed` and start recording. Also returns the
    /// first observation.
    pub fn rollout(&self, seed: u64) -> Result<(Rollout, i32), Error> {
        let environment = self.environment()?;
        let meter = AgentBudget::new(u64::MAX, u64::MAX);
        let mut world = self.create();
        world.attach_budget(meter.clone())?;
        let observation = world.reset_episode(seed)?;
        let rollout = Rollout {
            fuel: u64::MAX - meter.remaining()?.0,
            chain: Chain::start(environment, seed, &observation.to_le_bytes()),
            world,
            meter,
        };
        Ok((rollout, observation))
    }

    /// Check the signature, then run the rollout again from the seed and
    /// actions the verifier expects and compare every signed claim.
    ///
    /// The program needs the same module, limits and timeout setting, and the
    /// same `wasmer-world` version, as the one that made the receipt.
    pub fn verify_receipt(
        &self,
        envelope: &[u8],
        key: &PublicKey,
        seed: u64,
        actions: &[i32],
    ) -> Result<Receipt, ReceiptError> {
        let claim = receipt::verify(envelope, key)?;
        // Refuse before running the guest when the inputs already differ.
        claim.environment.matches(&self.environment()?)?;
        if claim.seed != seed {
            return Err(receipt::Error::Mismatch("seed").into());
        }
        if claim.steps != actions.len() as u64 {
            return Err(receipt::Error::Mismatch("steps").into());
        }
        let (mut rollout, _) = self.rollout(seed)?;
        for &action in actions {
            rollout.step(action)?;
        }
        claim.matches(&rollout.finish())?;
        Ok(claim)
    }
}

impl Rollout {
    /// Run one step and add it to the record.
    pub fn step(&mut self, action: i32) -> Result<Step, ReceiptError> {
        let before = self.meter.remaining()?.0;
        let start = self.world.snapshot();
        let step = self.world.step(action)?;
        let spent = before - self.meter.remaining()?.0;
        if let Err(error) = self.chain.push(link(
            &action.to_le_bytes(),
            &step.observation.to_le_bytes(),
            &step,
        )) {
            self.world.rewind(&start)?;
            return Err(error.into());
        }
        self.fuel += spent;
        Ok(step)
    }

    /// Stop recording. The receipt still needs [`Receipt::sign`].
    pub fn finish(self) -> Receipt {
        let (number, done) = self.world.episode();
        let mut episode = number.to_le_bytes().to_vec();
        episode.push(u8::from(done));
        let state = compute_slot_memory_group_digest(&self.world.image);
        self.chain
            .finish(self.fuel, compute_world_state_digest(&state, &episode))
    }
}

/// Check the signature and the hash chain against a transcript of actions and
/// results, without running the guest. The signer is still trusted for the
/// results themselves, the fuel and the final state.
pub fn verify_transcript(
    envelope: &[u8],
    key: &PublicKey,
    observation: i32,
    steps: &[(i32, Step)],
) -> Result<Receipt, receipt::Error> {
    let claim = receipt::verify(envelope, key)?;
    let bytes: Vec<_> = steps
        .iter()
        .map(|(action, step)| (action.to_le_bytes(), step.observation.to_le_bytes(), step))
        .collect();
    claim.check_transcript(
        &observation.to_le_bytes(),
        bytes
            .iter()
            .map(|(action, observation, step)| link(action, observation, step)),
    )?;
    Ok(claim)
}
