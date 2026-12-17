//! Offline admission for a worker built for one deployment. No issuer state at runtime.
use std::fs::OpenOptions;
use std::io::Read;
use std::time::{SystemTime, UNIX_EPOCH};

use ring::signature::{ED25519, UnparsedPublicKey};

const MAX_BYTES: u64 = 256;
const SIGNATURE_BYTES: usize = 64;
const PRODUCT: &str = "unified-chronolab-v1";

fn timestamp(value: &str) -> Result<u64, ()> {
    let n = value.parse::<u64>().map_err(|_| ())?;
    (n.to_string() == value).then_some(n).ok_or(())
}

fn verify(bytes: &[u8], issuer: &[u8; 32], deployment: &str, now: u64) -> Result<(), ()> {
    let (payload, signature) = bytes.split_at(bytes.len().checked_sub(SIGNATURE_BYTES).ok_or(())?);
    UnparsedPublicKey::new(&ED25519, issuer)
        .verify(payload, signature)
        .map_err(|_| ())?;
    let mut fields = std::str::from_utf8(payload).map_err(|_| ())?.split('\n');
    if fields.next() != Some(PRODUCT)
        || fields.next() != Some(deployment)
        || !(1..=64).contains(&deployment.len())
        || !deployment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return Err(());
    }
    let start = timestamp(fields.next().ok_or(())?)?;
    let end = timestamp(fields.next().ok_or(())?)?;
    if fields.next() != Some("") || fields.next().is_some() || now < start || now >= end {
        return Err(());
    }
    Ok(())
}

fn read_license(path: &std::path::Path) -> Result<Vec<u8>, ()> {
    let mut input = OpenOptions::new();
    input.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        input.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let file = input.open(path).map_err(|_| ())?;
    let metadata = file.metadata().map_err(|_| ())?;
    if !metadata.is_file() || metadata.len() > MAX_BYTES {
        return Err(());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(());
    }
    Ok(bytes)
}

pub(crate) fn authorize() -> Result<(), ()> {
    let mut key = [0; 32];
    hex::decode_to_slice(option_env!("UNIFIED_BYOC_ISSUER").ok_or(())?, &mut key)
        .map_err(|_| ())?;
    let deployment = option_env!("UNIFIED_BYOC_DEPLOYMENT").ok_or(())?;
    let path = std::env::var_os("UNIFIED_BYOC_LICENSE").ok_or(())?;
    let bytes = read_license(path.as_ref())?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ())?
        .as_secs();
    verify(&bytes, &key, deployment, now)
}

#[cfg(test)]
mod tests;
