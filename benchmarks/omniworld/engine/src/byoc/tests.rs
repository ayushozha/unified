use super::*;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};

fn authority() -> Result<Ed25519KeyPair, ring::error::Unspecified> {
    let doc = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())?;
    Ed25519KeyPair::from_pkcs8(doc.as_ref()).map_err(|_| ring::error::Unspecified)
}

fn signed(pair: &Ed25519KeyPair, data: &[u8]) -> Vec<u8> {
    [data, pair.sign(data).as_ref()].concat()
}

const GRANT: &[u8] = b"unified-chronolab-v1\nwest_1.a\n99\n101\n";

#[test]
fn validity_is_half_open_and_scoped() -> Result<(), ring::error::Unspecified> {
    let pair = authority()?;
    let key = pair
        .public_key()
        .as_ref()
        .try_into()
        .expect("Ed25519 public key");
    let grant = signed(&pair, GRANT);
    for t in [98, 99, 100, 101, u64::MAX] {
        assert_eq!(
            verify(&grant, key, "west_1.a", t).is_ok(),
            (99..101).contains(&t)
        );
    }
    assert!(verify(&grant, key, "west_1.b", 100).is_err());
    assert!(verify(&signed(&authority()?, GRANT), key, "west_1.a", 100).is_err());
    Ok(())
}

#[test]
fn changes_truncations_and_trailing_bytes_are_rejected() -> Result<(), ring::error::Unspecified> {
    let pair = authority()?;
    let key = pair
        .public_key()
        .as_ref()
        .try_into()
        .expect("Ed25519 public key");
    let mut grant = signed(&pair, GRANT);
    for i in 0..grant.len() {
        assert!(verify(&grant[..i], key, "west_1.a", 100).is_err());
        grant[i] ^= 1;
        assert!(verify(&grant, key, "west_1.a", 100).is_err());
        grant[i] ^= 1;
    }
    grant.push(0);
    assert!(verify(&grant, key, "west_1.a", 100).is_err());
    Ok(())
}

#[test]
fn even_an_authentic_record_needs_canonical_fields() -> Result<(), ring::error::Unspecified> {
    let pair = authority()?;
    let key = pair
        .public_key()
        .as_ref()
        .try_into()
        .expect("Ed25519 public key");
    for malformed in [
        "unified-chronolab-v2\nwest_1.a\n99\n101\n",
        "unified-chronolab-v1\nwest_1.a\n99\n101",
        "unified-chronolab-v1\nwest_1.a\n99\n101\n\n",
        "unified-chronolab-v1\nwest_1.a\n99\n101\nmore\n",
        "unified-chronolab-v1\nwest_1.a\n099\n101\n",
        "unified-chronolab-v1\nwest_1.a\n+99\n101\n",
        "unified-chronolab-v1\nwest_1.a\n99\n18446744073709551616\n",
        "unified-chronolab-v1\nwest_1.a\n101\n99\n",
        "unified-chronolab-v1\nwest_1.a\n100\n100\n",
        "unified-chronolab-v1\nwest_1.a\n\n",
    ] {
        assert!(verify(&signed(&pair, malformed.as_bytes()), key, "west_1.a", 100).is_err());
    }
    for name in ["", "bad id", "ü", &"x".repeat(65)] {
        let bad = format!("{PRODUCT}\n{name}\n99\n101\n");
        assert!(verify(&signed(&pair, bad.as_bytes()), key, name, 100).is_err());
    }
    Ok(())
}

#[test]
fn read_only_bounded_files() -> std::io::Result<()> {
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("key");
    assert!(read_license(folder.path()).is_err());
    assert!(read_license(&file).is_err());
    std::fs::write(&file, [1; MAX_BYTES as usize])?;
    assert!(read_license(&file).is_ok());
    std::fs::write(&file, [1; MAX_BYTES as usize + 1])?;
    assert!(read_license(&file).is_err());
    Ok(())
}
