//! The signed payload: an in-toto Statement v1 with one fixed JSON form.
//! 64-bit integers are strings and the reward is its IEEE-754 bits, because
//! common JSON readers round large numbers.

use super::{Digest, Environment, Error, Receipt};
use serde::{Deserialize, Serialize};
use std::fmt::Write;

const STATEMENT_TYPE: &str = "https://in-toto.io/Statement/v1";
const PREDICATE_TYPE: &str = "https://github.com/ayushozha/unified/rollout-receipt/v1";
const SUBJECT_NAME: &str = "module";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Statement {
    #[serde(rename = "_type")]
    kind: String,
    subject: [Subject; 1],
    predicate_type: String,
    predicate: Predicate,
}

#[derive(Serialize, Deserialize)]
struct Subject {
    name: String,
    digest: Sha256Hex,
}

#[derive(Serialize, Deserialize)]
struct Sha256Hex {
    sha256: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Predicate {
    verifier: Sha256Hex,
    engine: String,
    memory_pages: u32,
    fuel_per_call: String,
    seed: String,
    steps: String,
    chain: String,
    fuel: String,
    reward_bits: String,
    terminated: bool,
    truncated: bool,
    final_state: String,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut out, byte| {
        // Writing to a String cannot fail.
        let _ = write!(out, "{byte:02x}");
        out
    })
}

fn digest(text: &str) -> Result<Digest, Error> {
    let mut out = [0; 32];
    if text.len() != 64 || !text.is_ascii() {
        return Err(Error::Malformed("digest"));
    }
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16)
            .map_err(|_| Error::Malformed("digest"))?;
    }
    Ok(out)
}

fn integer(text: &str) -> Result<u64, Error> {
    text.parse().map_err(|_| Error::Malformed("integer"))
}

/// Encode a value whose only map keys are strings and whose numbers are integers.
pub(super) fn json(value: &impl Serialize) -> Vec<u8> {
    serde_json::to_vec(value).expect("plain structs always serialize")
}

pub(super) fn encode(receipt: &Receipt) -> Vec<u8> {
    let env = &receipt.environment;
    json(&Statement {
        kind: STATEMENT_TYPE.into(),
        subject: [Subject {
            name: SUBJECT_NAME.into(),
            digest: Sha256Hex {
                sha256: hex(&env.module),
            },
        }],
        predicate_type: PREDICATE_TYPE.into(),
        predicate: Predicate {
            verifier: Sha256Hex {
                sha256: hex(&env.verifier),
            },
            engine: env.engine.clone(),
            memory_pages: env.memory_pages,
            fuel_per_call: env.fuel_per_call.to_string(),
            seed: receipt.seed.to_string(),
            steps: receipt.steps.to_string(),
            chain: hex(&receipt.chain),
            fuel: receipt.fuel.to_string(),
            reward_bits: hex(&receipt.reward.to_bits().to_be_bytes()),
            terminated: receipt.terminated,
            truncated: receipt.truncated,
            final_state: hex(&receipt.final_state),
        },
    })
}

pub(super) fn decode(bytes: &[u8]) -> Result<Receipt, Error> {
    let statement: Statement =
        serde_json::from_slice(bytes).map_err(|_| Error::Malformed("statement"))?;
    if statement.kind != STATEMENT_TYPE || statement.predicate_type != PREDICATE_TYPE {
        return Err(Error::Malformed("unknown statement or receipt version"));
    }
    let [subject] = statement.subject;
    let claim = statement.predicate;
    let reward = u64::from_str_radix(&claim.reward_bits, 16)
        .map(f64::from_bits)
        .map_err(|_| Error::Malformed("reward"))?;
    if !reward.is_finite() {
        return Err(Error::Malformed("reward"));
    }
    let receipt = Receipt {
        environment: Environment {
            module: digest(&subject.digest.sha256)?,
            verifier: digest(&claim.verifier.sha256)?,
            engine: claim.engine,
            memory_pages: claim.memory_pages,
            fuel_per_call: integer(&claim.fuel_per_call)?,
        },
        seed: integer(&claim.seed)?,
        steps: integer(&claim.steps)?,
        chain: digest(&claim.chain)?,
        fuel: integer(&claim.fuel)?,
        reward,
        terminated: claim.terminated,
        truncated: claim.truncated,
        final_state: digest(&claim.final_state)?,
    };
    // One rule covers spacing, key order, extra or repeated keys, letter case,
    // leading zeros and escapes.
    if encode(&receipt) != bytes {
        return Err(Error::NonCanonical);
    }
    Ok(receipt)
}
