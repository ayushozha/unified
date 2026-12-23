//! Signed receipts for deterministic rollouts.
//!
//! A [`Receipt`] commits to a module, a seed, every action and step result in
//! order, the fuel, the reward and the final state. It is signed as an in-toto
//! Statement v1 in a DSSE envelope with Ed25519 (RFC 8032). The same rollout
//! always gives the same bytes, so a receipt holds no timestamp.
//!
//! A valid signature shows who made the claim. Only running the rollout again
//! shows that the claim is true.

mod envelope;
#[cfg(test)]
mod tests;
mod wire;
pub use envelope::{MAX_ENVELOPE_BYTES, PublicKey, SigningKey, verify};

use sha2::{Digest as _, Sha256};

/// A 256-bit digest.
pub type Digest = [u8; 32];

const CHAIN_DOMAIN: &[u8] = b"wlk-rollout-chain-v1\0";

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("invalid signing key")]
    Key,
    #[error("the public key has small order and cannot identify a signer")]
    WeakKey,
    #[error("signature does not match the receipt and public key")]
    Signature,
    #[error("malformed receipt: {0}")]
    Malformed(&'static str),
    #[error("receipt is not in its canonical encoding")]
    NonCanonical,
    #[error("invalid rollout: {0}")]
    Rollout(&'static str),
    #[error("receipt does not match the rollout: {0}")]
    Mismatch(&'static str),
}

/// Everything besides the seed and the actions that can change a result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Environment {
    /// SHA-256 of the WebAssembly module.
    pub module: Digest,
    /// SHA-256 of the code that computed the reward. Equal to `module` when
    /// the environment scores itself.
    pub verifier: Digest,
    /// Engine version and the settings that affect execution.
    pub engine: String,
    /// Linear memory limit in 64 KiB pages.
    pub memory_pages: u32,
    /// Fuel available to each guest call.
    pub fuel_per_call: u64,
}

/// One committed transition. The caller defines the byte encodings.
#[derive(Debug, Clone, Copy)]
pub struct Step<'a> {
    pub action: &'a [u8],
    pub observation: &'a [u8],
    pub reward: f64,
    pub terminated: bool,
    pub truncated: bool,
}

/// A rollout in progress: a hash chain over its ordered steps.
#[derive(Debug, Clone)]
pub struct Chain {
    environment: Environment,
    seed: u64,
    head: Digest,
    steps: u64,
    reward: f64,
    terminated: bool,
    truncated: bool,
}

fn sized(hash: Sha256, bytes: &[u8]) -> Sha256 {
    hash.chain_update((bytes.len() as u64).to_le_bytes())
        .chain_update(bytes)
}

impl Chain {
    /// Start from the environment, the seed and the observation after reset.
    pub fn start(environment: Environment, seed: u64, observation: &[u8]) -> Self {
        let hash = Sha256::new()
            .chain_update(CHAIN_DOMAIN)
            .chain_update(environment.module)
            .chain_update(environment.verifier);
        let hash = sized(hash, environment.engine.as_bytes())
            .chain_update(environment.memory_pages.to_le_bytes())
            .chain_update(environment.fuel_per_call.to_le_bytes())
            .chain_update(seed.to_le_bytes());
        Self {
            head: sized(hash, observation).finalize().into(),
            environment,
            seed,
            steps: 0,
            reward: 0.0,
            terminated: false,
            truncated: false,
        }
    }

    /// Append one step. A refused step leaves the chain unchanged.
    pub fn push(&mut self, step: Step<'_>) -> Result<(), Error> {
        if self.terminated || self.truncated {
            return Err(Error::Rollout("step after the end of the episode"));
        }
        let reward = self.reward + step.reward;
        if !reward.is_finite() {
            return Err(Error::Rollout("reward is not finite"));
        }
        let hash = Sha256::new()
            .chain_update(self.head)
            .chain_update(self.steps.to_le_bytes());
        self.head = sized(sized(hash, step.action), step.observation)
            .chain_update(step.reward.to_bits().to_le_bytes())
            .chain_update([u8::from(step.terminated) | u8::from(step.truncated) << 1])
            .finalize()
            .into();
        self.steps += 1;
        self.reward = reward;
        self.terminated = step.terminated;
        self.truncated = step.truncated;
        Ok(())
    }

    /// Close the rollout with its total fuel and the digest of its final state.
    pub fn finish(self, fuel: u64, final_state: Digest) -> Receipt {
        Receipt {
            environment: self.environment,
            seed: self.seed,
            steps: self.steps,
            chain: self.head,
            fuel,
            reward: self.reward,
            terminated: self.terminated,
            truncated: self.truncated,
            final_state,
        }
    }
}

/// The deterministic claim that gets signed.
#[derive(Debug, Clone)]
pub struct Receipt {
    pub environment: Environment,
    pub seed: u64,
    pub steps: u64,
    /// Last link of the hash chain.
    pub chain: Digest,
    /// Fuel used by the reset and every committed step.
    pub fuel: u64,
    /// Step rewards added in order, starting from zero.
    pub reward: f64,
    /// Neither flag is set when the rollout stopped before the episode ended.
    pub terminated: bool,
    pub truncated: bool,
    pub final_state: Digest,
}

fn compare(checks: &[(&'static str, bool)]) -> Result<(), Error> {
    match checks.iter().find(|(_, same)| !same) {
        Some((field, _)) => Err(Error::Mismatch(field)),
        None => Ok(()),
    }
}

impl Environment {
    /// Name the first setting that differs from `actual`.
    pub fn matches(&self, actual: &Self) -> Result<(), Error> {
        compare(&[
            ("module", self.module == actual.module),
            ("verifier", self.verifier == actual.verifier),
            ("engine", self.engine == actual.engine),
            ("memory limit", self.memory_pages == actual.memory_pages),
            ("fuel limit", self.fuel_per_call == actual.fuel_per_call),
        ])
    }
}

impl Receipt {
    /// Name the first claim that differs from an independent result.
    pub fn matches(&self, actual: &Self) -> Result<(), Error> {
        self.environment.matches(&actual.environment)?;
        let ended = |r: &Self| (r.terminated, r.truncated);
        compare(&[
            ("seed", self.seed == actual.seed),
            ("steps", self.steps == actual.steps),
            ("chain", self.chain == actual.chain),
            ("fuel", self.fuel == actual.fuel),
            ("reward", self.reward.to_bits() == actual.reward.to_bits()),
            ("end flags", ended(self) == ended(actual)),
            ("final state", self.final_state == actual.final_state),
        ])
    }

    /// Check a transcript against the chain and the totals it determines,
    /// without running the guest. Fuel and final state rest on the signature.
    pub fn check_transcript<'a>(
        &self,
        observation: &[u8],
        steps: impl IntoIterator<Item = Step<'a>>,
    ) -> Result<(), Error> {
        let mut chain = Chain::start(self.environment.clone(), self.seed, observation);
        for step in steps {
            chain.push(step)?;
        }
        self.matches(&chain.finish(self.fuel, self.final_state))
    }
}
