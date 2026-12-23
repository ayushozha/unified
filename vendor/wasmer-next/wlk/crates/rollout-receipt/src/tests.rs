use super::envelope::{seal, verify_bytes};
use super::*;
use ring::signature::{ED25519, UnparsedPublicKey};

fn bytes<const N: usize>(hex: &str) -> [u8; N] {
    assert_eq!(hex.len(), 2 * N);
    std::array::from_fn(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).expect("hex"))
}

/// RFC 8032 section 7.1: private key, public key, message, signature.
const RFC_8032: [(&str, &str, &[u8], &str); 4] = [
    (
        "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60",
        "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
        b"",
        "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
    ),
    (
        "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb",
        "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
        b"\x72",
        "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00",
    ),
    (
        "c5aa8df43f9f837bedb7442f31dcb7b166d38535076f094b85ce3a2e0b4458f7",
        "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025",
        b"\xaf\x82",
        "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a",
    ),
    (
        "833fe62409237b9d62ec77587520911e9a759cec1d19755b7da901b96dca3d42",
        "ec172b93ad5e563bf4932c70e1245034c35467ef2efd4d64ebf819683467e2bf",
        b"\xdd\xaf\x35\xa1\x93\x61\x7a\xba\xcc\x41\x73\x49\xae\x20\x41\x31\
          \x12\xe6\xfa\x4e\x89\xa9\x7e\xa2\x0a\x9e\xee\xe6\x4b\x55\xd3\x9a\
          \x21\x92\x99\x2a\x27\x4f\xc1\xa8\x36\xba\x3c\x23\xa3\xfe\xeb\xbd\
          \x45\x4d\x44\x23\x64\x3c\xe8\x0e\x2a\x9a\xc9\x4f\xa5\x4c\xa4\x9f",
        "dc2a4459e7369633a52b1bf277839a00201009a3efbf3ecb69bea2186c26b58909351fc9ac90b3ecfdfbc7c66431e0303dca179c138ac17ad9bef1177331a704",
    ),
];

/// A published RFC 8032 test key, never a real one.
fn key() -> SigningKey {
    SigningKey::from_seed(&bytes(RFC_8032[0].0)).expect("valid key")
}

fn sample() -> Receipt {
    let environment = Environment {
        module: [1; 32],
        verifier: [2; 32],
        engine: "engine \"8\" / fuel".into(),
        memory_pages: 256,
        fuel_per_call: 1_000_000,
    };
    let mut chain = Chain::start(environment, u64::MAX, b"first");
    for (i, reward) in [0.1, 0.2, -0.0].into_iter().enumerate() {
        chain
            .push(Step {
                action: &[i as u8],
                observation: b"seen",
                reward,
                terminated: i == 2,
                truncated: false,
            })
            .expect("valid step");
    }
    chain.finish(4321, [3; 32])
}

#[test]
fn rfc_8032_vectors_pass_through_the_signing_path() {
    for (private, public, message, signature) in RFC_8032 {
        let key = SigningKey::from_seed(&bytes(private)).expect("valid key");
        assert_eq!(key.public_key(), bytes(public));
        assert_eq!(key.sign_bytes(message).as_ref(), bytes::<64>(signature));
        assert_eq!(
            verify_bytes(message, &bytes::<64>(signature), &bytes(public)),
            Ok(())
        );
        assert_eq!(
            verify_bytes(b"other", &bytes::<64>(signature), &bytes(public)),
            Err(Error::Signature)
        );
    }
}

#[test]
fn a_signed_receipt_round_trips_and_its_format_is_pinned() {
    let envelope = sample().sign(&key());
    assert_eq!(envelope, sample().sign(&key()));
    let read = verify(&envelope, &key().public_key()).expect("valid");
    assert_eq!(read.matches(&sample()), Ok(()));
    assert_eq!((read.seed, read.steps, read.fuel), (u64::MAX, 3, 4321));
    assert_eq!(read.reward.to_bits(), (0.1f64 + 0.2).to_bits());
    // Changing this digest breaks every issued receipt. Use a new version instead.
    assert_eq!(
        <[u8; 32]>::from(Sha256::digest(&envelope)),
        bytes("50685043ee5dd38005f45c8643a205abf5d95769ee26c2a63f258e924cef16d6")
    );
}

#[test]
fn every_flipped_or_missing_byte_is_refused() {
    let envelope = sample().sign(&key());
    let public = key().public_key();
    for i in 0..envelope.len() {
        let mut changed = envelope.clone();
        changed[i] ^= 1;
        assert!(verify(&changed, &public).is_err(), "accepted a flip at {i}");
        assert!(
            verify(&envelope[..i], &public).is_err(),
            "accepted {i} bytes"
        );
    }
}

#[test]
fn other_spellings_of_an_envelope_are_refused() {
    let text = String::from_utf8(sample().sign(&key())).expect("JSON");
    let public = key().public_key();
    let spellings = [
        format!(" {text}"),
        format!("{text}\n"),
        text.replacen(':', ": ", 1),
        text.replacen('{', "{\"extra\":1,", 1),
        text.replacen("{\"sig\"", "{\"keyid\":\"a\",\"sig\"", 1),
        text.replace("application/", "application\\/"),
        text.replace("==\"", "\""),
        text.replace("]}", ",{\"sig\":\"\"}]}"),
    ];
    for spelling in spellings {
        assert_ne!(spelling, text);
        let result = verify(spelling.as_bytes(), &public);
        assert!(
            matches!(result, Err(Error::NonCanonical | Error::Malformed(_))),
            "{spelling}: {result:?}"
        );
    }
    let huge = vec![b' '; MAX_ENVELOPE_BYTES + 1];
    assert!(matches!(verify(&huge, &public), Err(Error::Malformed(_))));
}

/// The signature is valid here, so only the payload rules can refuse.
#[test]
fn other_spellings_of_a_signed_payload_are_refused() {
    let text = String::from_utf8(wire::encode(&sample())).expect("JSON");
    let check = |payload: &str| verify(&seal(payload.as_bytes(), &key()), &key().public_key());
    assert!(check(&text).is_ok());
    for (from, to) in [
        ("{\"_type\"", "{ \"_type\""),
        ("{\"_type\"", "{\"extra\":1,\"_type\""),
        ("\"fuel\":\"4321\"", "\"fuel\":\"04321\""),
        ("\"fuel\":\"4321\"", "\"fuel\":\"+4321\""),
        ("\"fuel\":\"4321\"", "\"fuel\":4321"),
        ("\"fuel\":\"4321\"", "\"fuel\":\"1\",\"fuel\":\"4321\""),
        ("\"steps\":\"3\"", "\"steps\":\"-3\""),
        ("\"rewardBits\":\"3fd3", "\"rewardBits\":\"3FD3"),
        // Infinity and NaN.
        (
            "\"rewardBits\":\"3fd3333333333334",
            "\"rewardBits\":\"7ff0000000000000",
        ),
        (
            "\"rewardBits\":\"3fd3333333333334",
            "\"rewardBits\":\"7ff8000000000000",
        ),
        ("\"terminated\":true", "\"terminated\":1"),
        ("0101", "01"),
        ("0303", "zz03"),
        ("0303", "é03"),
        ("rollout-receipt/v1", "rollout-receipt/v2"),
        ("Statement/v1", "Statement/v0.1"),
        ("\"name\":\"module\"", "\"name\":\"other\""),
    ] {
        let edited = text.replacen(from, to, 1);
        assert_ne!(edited, text, "{from} is not in {text}");
        let result = check(&edited);
        assert!(
            matches!(result, Err(Error::NonCanonical | Error::Malformed(_))),
            "{to}: {result:?}"
        );
    }
}

/// A signature over the bare payload, or for another payload type, is not a
/// receipt signature.
#[test]
fn signatures_are_bound_to_the_payload_type() {
    use base64::{Engine, prelude::BASE64_STANDARD};
    let payload = wire::encode(&sample());
    let envelope = String::from_utf8(sample().sign(&key())).expect("JSON");
    let (head, _) = envelope.split_once("\"sig\":\"").expect("signature");
    let mut other = format!("DSSEv1 10 text/plain {} ", payload.len()).into_bytes();
    other.extend(&payload);
    for message in [&payload, &other] {
        let sig = BASE64_STANDARD.encode(key().sign_bytes(message));
        let forged = format!("{head}\"sig\":\"{sig}\"}}]}}");
        assert!(matches!(
            verify(forged.as_bytes(), &key().public_key()),
            Err(Error::Signature)
        ));
    }
}

#[test]
fn small_order_keys_are_refused() {
    // The neutral element as the key and R, with S = 0, fits every message.
    let mut signature = [0; 64];
    signature[0] = 1;
    let mut neutral = [0; 32];
    neutral[0] = 1;
    assert!(
        UnparsedPublicKey::new(&ED25519, &neutral)
            .verify(b"any message", &signature)
            .is_ok(),
        "ring now refuses this key itself"
    );
    for sign in [0, 0x80] {
        neutral[31] = sign;
        assert_eq!(
            verify_bytes(b"any message", &signature, &neutral),
            Err(Error::WeakKey)
        );
    }
}

#[test]
fn field_boundaries_are_part_of_the_chain() {
    let run = |action: &[u8], observation: &[u8]| {
        let mut chain = Chain::start(sample().environment, 0, b"");
        chain.push(Step {
            action,
            observation,
            reward: 0.0,
            terminated: false,
            truncated: false,
        })?;
        Ok::<_, Error>(chain.finish(0, [0; 32]).chain)
    };
    assert_ne!(run(b"ab", b"c"), run(b"a", b"bc"));
}

#[test]
fn steps_after_the_end_and_infinite_rewards_are_refused() {
    let step = |reward, truncated| Step {
        action: b"",
        observation: b"",
        reward,
        terminated: false,
        truncated,
    };
    let mut chain = Chain::start(sample().environment, 0, b"");
    assert!(chain.push(step(f64::NAN, false)).is_err());
    assert!(chain.push(step(f64::MAX, false)).is_ok());
    assert!(chain.push(step(f64::MAX, false)).is_err());
    assert!(chain.push(step(0.0, true)).is_ok());
    assert!(chain.push(step(0.0, false)).is_err());
    assert_eq!(chain.finish(0, [0; 32]).steps, 2);
}
