//! What each world may reach, and when it may send.
use serde::Serialize;
use std::{
    net::{IpAddr, SocketAddr},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
};
use wlk_vnet::{NetworkPolicy, PolicyDirection, PolicyTransport, ports::PortRange};

/// Sends and refusals kept per step. A guest that floods the network cannot grow the host's
/// memory: past this, entries are counted and dropped.
const MAX_ENTRIES: usize = 65_536;
/// Turn values that are no world's index.
const ANYONE: usize = usize::MAX;
const NOBODY: usize = usize::MAX - 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    Tcp,
    Udp,
}

impl From<PolicyTransport> for Transport {
    fn from(transport: PolicyTransport) -> Self {
        match transport {
            PolicyTransport::Tcp => Self::Tcp,
            PolicyTransport::Udp => Self::Udp,
        }
    }
}

/// Lets world `from` reach `port` of world `to`. A UDP answer needs a grant of its own.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Grant {
    pub from: String,
    pub to: String,
    pub port: u16,
    pub transport: Transport,
}

/// One admitted datagram, or TCP connection, to another world.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Message {
    pub from: String,
    pub to: String,
    pub port: u16,
    pub transport: Transport,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DenialReason {
    NotGranted,
    OutOfTurn,
}

/// Something a world tried and was refused.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Denial {
    pub from: String,
    pub address: SocketAddr,
    pub transport: Transport,
    pub reason: DenialReason,
}

/// What the worlds sent, and were refused, since the last [`Turns::take`].
#[derive(Debug, Default)]
pub(crate) struct Traffic {
    pub messages: Vec<Message>,
    pub denials: Vec<Denial>,
    pub dropped: u64,
}

/// Who may send now, and what was sent.
#[derive(Debug)]
pub(crate) struct Turns {
    holder: AtomicUsize,
    traffic: Mutex<Traffic>,
}

impl Turns {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            holder: AtomicUsize::new(NOBODY),
            traffic: Mutex::default(),
        })
    }
    pub fn give(&self, world: usize) {
        self.holder.store(world, Ordering::Release);
    }
    pub fn open(&self) {
        self.give(ANYONE);
    }
    pub fn close(&self) {
        self.give(NOBODY);
    }
    fn allows(&self, world: usize) -> bool {
        let holder = self.holder.load(Ordering::Acquire);
        holder == ANYONE || holder == world
    }
    pub fn take(&self) -> Traffic {
        std::mem::take(&mut *self.traffic())
    }
    fn traffic(&self) -> MutexGuard<'_, Traffic> {
        self.traffic.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug)]
pub(crate) struct Peer {
    pub name: String,
    pub address: IpAddr,
    pub port: u16,
    pub transport: Transport,
}

/// The admission policy of one world's namespace.
#[derive(Debug)]
pub(crate) struct Link {
    pub index: usize,
    pub name: String,
    pub address: IpAddr,
    /// What this world may reach.
    pub reaches: Vec<Peer>,
    /// Peers granted TCP to this world. `accept` asks for the client's address as an
    /// outbound one, so their ephemeral ports are admitted.
    pub accepts: Vec<IpAddr>,
    pub turns: Arc<Turns>,
}

impl Link {
    fn refuse(&self, address: SocketAddr, transport: Transport, reason: DenialReason) -> bool {
        let mut traffic = self.turns.traffic();
        if traffic.denials.len() < MAX_ENTRIES {
            traffic.denials.push(Denial {
                from: self.name.clone(),
                address,
                transport,
                reason,
            });
        } else {
            traffic.dropped += 1;
        }
        false
    }
}

impl NetworkPolicy for Link {
    fn allows_transport(
        &self,
        addr: SocketAddr,
        direction: PolicyDirection,
        transport: PolicyTransport,
    ) -> bool {
        let transport = transport.into();
        let addr = SocketAddr::new(addr.ip().to_canonical(), addr.port());
        let ip = addr.ip();
        // The world's own namespace. Binding any other address would let it pose as a peer.
        if ip.is_loopback() || ip.is_unspecified() || ip == self.address {
            return true;
        }
        if direction == PolicyDirection::Inbound {
            return self.refuse(addr, transport, DenialReason::NotGranted);
        }
        let granted = self
            .reaches
            .iter()
            .find(|p| (p.address, p.port, p.transport) == (ip, addr.port(), transport));
        let Some(peer) = granted else {
            let ephemeral = PortRange::default();
            return if transport == Transport::Tcp
                && self.accepts.contains(&ip)
                && (ephemeral.low..=ephemeral.high).contains(&addr.port())
            {
                true
            } else {
                self.refuse(addr, transport, DenialReason::NotGranted)
            };
        };
        if !self.turns.allows(self.index) {
            return self.refuse(addr, transport, DenialReason::OutOfTurn);
        }
        let mut traffic = self.turns.traffic();
        if traffic.messages.len() < MAX_ENTRIES {
            traffic.messages.push(Message {
                from: self.name.clone(),
                to: peer.name.clone(),
                port: peer.port,
                transport,
            });
        } else {
            traffic.dropped += 1;
        }
        true
    }

    fn allows_socket(&self, addr: SocketAddr, direction: PolicyDirection) -> bool {
        self.allows_transport(addr, direction, PolicyTransport::Tcp)
    }
    fn allows_domain(&self, _: &str) -> bool {
        false
    }
    fn resolved_domain(&self, _: &str, _: &[IpAddr]) {}
    // Either could change the namespace's addresses or forge frames.
    fn allows_netlink(&self) -> bool {
        false
    }
    fn allows_packet(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests;
