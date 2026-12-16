//! Lossless socket addresses and length-bounded guest control messages.
use super::Error;
use bincode::{Decode, Encode, config::standard};
use std::net::{SocketAddr, SocketAddrV6};
use wlk_vnet::Control;

// Bincode's SocketAddrV6 omits the flow and scope. Keep both on the tape.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
pub(super) enum Address {
    V4(std::net::SocketAddrV4),
    V6([u8; 16], u16, u32, u32),
}

impl From<SocketAddr> for Address {
    fn from(a: SocketAddr) -> Self {
        match a {
            SocketAddr::V4(v) => Self::V4(v),
            SocketAddr::V6(v) => Self::V6(v.ip().octets(), v.port(), v.flowinfo(), v.scope_id()),
        }
    }
}

impl From<Address> for SocketAddr {
    fn from(a: Address) -> Self {
        match a {
            Address::V4(v) => Self::V4(v),
            Address::V6(ip, port, flow, scope) => {
                Self::V6(SocketAddrV6::new(ip.into(), port, flow, scope))
            }
        }
    }
}

// Same accounting as the wasm32 kernel's net::OPTMEM_MAX and cmsghdr.
const CONTROL_LIMIT: usize = 128 * 1024;
fn charge(used: &mut usize, len: usize) -> Result<(), Error> {
    *used = used
        .checked_add(12)
        .and_then(|n| n.checked_add(len))
        .filter(|n| *n <= CONTROL_LIMIT)
        .ok_or(Error::Limit)?;
    Ok(())
}

pub(super) fn encode_control(messages: &[Control]) -> Result<Vec<u8>, Error> {
    let mut used = 0;
    let mut bytes = Vec::new();
    for c in messages {
        charge(&mut used, c.data.len())?;
        bincode::encode_into_std_write(
            (c.level, c.kind, c.data.as_slice()),
            &mut bytes,
            standard(),
        )
        .map_err(|_| Error::Limit)?;
    }
    Ok(bytes)
}

pub(super) fn decode_control(mut bytes: &[u8]) -> Result<Vec<Control>, Error> {
    let mut used = 0;
    let mut messages = Vec::new();
    while !bytes.is_empty() {
        let ((level, kind, data), n) =
            bincode::borrow_decode_from_slice::<(i32, i32, &[u8]), _>(bytes, standard())
                .map_err(|_| Error::Corrupt)?;
        charge(&mut used, data.len())?;
        messages.push(Control {
            level,
            kind,
            data: data.to_vec(),
        });
        bytes = &bytes[n..];
    }
    Ok(messages)
}
