//! DSSE v1 envelopes with exactly one Ed25519 signature.

use super::{Error, Receipt, wire};
use base64::{Engine, prelude::BASE64_STANDARD};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use serde::{Deserialize, Serialize};

/// Larger envelopes are refused before any parsing. A receipt has a fixed
/// size apart from the engine name, and is about 1.4 KiB.
pub const MAX_ENVELOPE_BYTES: usize = 16 * 1024;

const PAYLOAD_TYPE: &str = "application/vnd.in-toto+json";

/// Ed25519 public key bytes, as in RFC 8032.
pub type PublicKey = [u8; 32];

/// Encodings of points of order 1, 2, 4 and 8, ignoring the sign bit. One
/// signature under such a key can fit many messages. libsodium refuses the
/// same list.
const SMALL_ORDER: [PublicKey; 7] = [
    [0; 32],
    ends(0x01, 0x00, 0x00),
    [
        0x26, 0xe8, 0x95, 0x8f, 0xc2, 0xb2, 0x27, 0xb0, 0x45, 0xc3, 0xf4, 0x89, 0xf2, 0xef, 0x98,
        0xf0, 0xd5, 0xdf, 0xac, 0x05, 0xd3, 0xc6, 0x33, 0x39, 0xb1, 0x38, 0x02, 0x88, 0x6d, 0x53,
        0xfc, 0x05,
    ],
    [
        0xc7, 0x17, 0x6a, 0x70, 0x3d, 0x4d, 0xd8, 0x4f, 0xba, 0x3c, 0x0b, 0x76, 0x0d, 0x10, 0x67,
        0x0f, 0x2a, 0x20, 0x53, 0xfa, 0x2c, 0x39, 0xcc, 0xc6, 0x4e, 0xc7, 0xfd, 0x77, 0x92, 0xac,
        0x03, 0x7a,
    ],
    ends(0xec, 0xff, 0x7f),
    ends(0xed, 0xff, 0x7f),
    ends(0xee, 0xff, 0x7f),
];

const fn ends(first: u8, middle: u8, last: u8) -> PublicKey {
    let mut key = [middle; 32];
    key[0] = first;
    key[31] = last;
    key
}

/// A caller-supplied Ed25519 private key. This crate never creates or stores one.
pub struct SigningKey(Ed25519KeyPair);

impl SigningKey {
    /// Load the 32-byte private key defined by RFC 8032.
    pub fn from_seed(seed: &[u8; 32]) -> Result<Self, Error> {
        Ed25519KeyPair::from_seed_unchecked(seed)
            .map(Self)
            .map_err(|_| Error::Key)
    }

    pub fn public_key(&self) -> PublicKey {
        let mut key = [0; 32];
        key.copy_from_slice(self.0.public_key().as_ref());
        key
    }

    pub(super) fn sign_bytes(&self, message: &[u8]) -> ring::signature::Signature {
        self.0.sign(message)
    }
}

pub(super) fn verify_bytes(message: &[u8], signature: &[u8], key: &PublicKey) -> Result<(), Error> {
    let mut unsigned = *key;
    unsigned[31] &= 0x7f;
    if SMALL_ORDER.contains(&unsigned) {
        return Err(Error::WeakKey);
    }
    UnparsedPublicKey::new(&ED25519, key)
        .verify(message, signature)
        .map_err(|_| Error::Signature)
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Envelope {
    payload_type: String,
    payload: String,
    signatures: [Signature; 1],
}

#[derive(Serialize, Deserialize)]
struct Signature {
    sig: String,
}

/// DSSE pre-authentication encoding: what is actually signed.
fn pre_authentication(payload: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "DSSEv1 {} {PAYLOAD_TYPE} {} ",
        PAYLOAD_TYPE.len(),
        payload.len()
    )
    .into_bytes();
    out.extend_from_slice(payload);
    out
}

/// Sign a payload into a canonical envelope.
pub(super) fn seal(payload: &[u8], key: &SigningKey) -> Vec<u8> {
    let signature = key.sign_bytes(&pre_authentication(payload));
    wire::json(&Envelope {
        payload_type: PAYLOAD_TYPE.into(),
        payload: BASE64_STANDARD.encode(payload),
        signatures: [Signature {
            sig: BASE64_STANDARD.encode(signature),
        }],
    })
}

impl Receipt {
    /// Sign into a canonical DSSE envelope. Ed25519 is deterministic, so the
    /// same receipt and key always give the same bytes.
    pub fn sign(&self, key: &SigningKey) -> Vec<u8> {
        seal(&wire::encode(self), key)
    }
}

/// Check the envelope and its signature against a key the caller trusts.
/// This shows who signed the receipt, not that the rollout happened.
pub fn verify(envelope: &[u8], key: &PublicKey) -> Result<Receipt, Error> {
    if envelope.len() > MAX_ENVELOPE_BYTES {
        return Err(Error::Malformed("envelope is too large"));
    }
    let parsed: Envelope =
        serde_json::from_slice(envelope).map_err(|_| Error::Malformed("envelope"))?;
    if parsed.payload_type != PAYLOAD_TYPE {
        return Err(Error::Malformed("payload type"));
    }
    if wire::json(&parsed) != envelope {
        return Err(Error::NonCanonical);
    }
    // The standard engine refuses missing padding and stray trailing bits.
    let decode = |text: &str| {
        BASE64_STANDARD
            .decode(text)
            .map_err(|_| Error::Malformed("base64"))
    };
    let payload = decode(&parsed.payload)?;
    let [signature] = &parsed.signatures;
    verify_bytes(&pre_authentication(&payload), &decode(&signature.sig)?, key)?;
    wire::decode(&payload)
}
