//! In-process rollback of paused, fixed-topology virtual network namespaces.
use crate::{BackendStream, MemoryStream, Net, NetResult, TcpSocket, UdpSocket, stream, tcp, udp};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Weak},
};
use wlk_abi::Errno;

pub(crate) fn charge(remaining: &mut usize, bytes: usize) -> NetResult<()> {
    *remaining = remaining.checked_sub(bytes).ok_or(Errno::ENOBUFS)?;
    Ok(())
}

#[derive(Default)]
struct Sockets {
    tcp: Vec<Arc<TcpSocket>>,
    udp: Vec<Arc<UdpSocket>>,
}

fn sockets(nets: &[Arc<Net>]) -> NetResult<Sockets> {
    let mut all = Sockets::default();
    let mut seen = BTreeSet::new();
    for net in nets {
        // Preserve the port table's ordering and release its lock before
        // acquiring socket locks. Never drop a final socket under the net lock.
        let state = net.state();
        if !seen.insert(std::ptr::from_ref(&*state)) {
            return Err(Errno::EINVAL);
        }
        all.tcp
            .extend(state.tcp.entries().filter_map(|(_, s)| s.upgrade()));
        all.udp
            .extend(state.udp.entries().filter_map(|(_, s)| s.upgrade()));
    }
    Ok(all)
}

/// An immutable, reusable image of the namespace-local TCP and UDP queues.
/// This does not own any socket or capture backend traffic. The caller must
/// pause traffic, callbacks and timers across **all** participating namespaces
/// for capture and restore, and keep configuration and topology fixed.
/// Restore rejects missing/replaced endpoints before changing any queue.
pub struct NamespaceQueues {
    networks: Vec<Weak<Net>>,
    tcp: Vec<tcp::Saved>,
    udp: Vec<udp::Saved>,
    streams: Vec<(Weak<stream::Conn>, stream::Queues)>,
    bytes: usize,
}

impl NamespaceQueues {
    /// Limit queued payload, including held writes and UDP socket charges.
    /// Fixed metadata for the live sockets is outside this byte budget.
    pub fn capture(nets: &[Arc<Net>], limit: usize) -> NetResult<Self> {
        Self::capture_with_links(nets, &[], limit)
    }

    /// Also save the in-memory links owned by a paused switch. Each entry
    /// identifies its client wrapper and the accepted end of that same pair.
    /// Remote transports outside this explicit set remain unsupported.
    pub fn capture_with_links(
        nets: &[Arc<Net>],
        pairs: &[(Arc<dyn BackendStream>, Arc<MemoryStream>)],
        limit: usize,
    ) -> NetResult<Self> {
        let all = sockets(nets)?;
        let mut remaining = limit;
        let mut links = BTreeMap::new();
        let mut streams = Vec::new();
        let mut backends = BTreeSet::new();
        for (client, accepted) in pairs {
            // Compare object identities only while the owning Arcs are alive.
            if !backends.insert(Arc::as_ptr(client).cast::<()>())
                || !backends.insert(Arc::as_ptr(accepted).cast::<()>())
            {
                return Err(Errno::EINVAL);
            }
            let conn = &accepted.conn;
            streams.push((Arc::downgrade(conn), conn.capture(&mut remaining)?));
        }
        let mut tcp = Vec::new();
        for socket in all.tcp {
            let saved = socket.save_queues()?;
            if let Some(remote) = saved.remote()
                && !backends.contains(&remote.as_ptr().cast::<()>())
            {
                return Err(Errno::EOPNOTSUPP);
            }
            if let Some((conn, side)) = saved.link() {
                let mask = links.entry(conn.as_ptr()).or_insert(0u8);
                if *mask == 0 {
                    let queues = conn
                        .upgrade()
                        .ok_or(Errno::ESTALE)?
                        .capture(&mut remaining)?;
                    streams.push((conn.clone(), queues));
                }
                *mask |= 1 << side;
            }
            tcp.push(saved);
        }
        // One side alone could rewind a live peer outside this group.
        if links.values().any(|mask| *mask != 3) {
            return Err(Errno::EXDEV);
        }
        let udp = all
            .udp
            .iter()
            .map(|s| s.save_queues(&mut remaining))
            .collect::<NetResult<_>>()?;
        Ok(Self {
            networks: nets.iter().map(Arc::downgrade).collect(),
            tcp,
            udp,
            streams,
            bytes: limit - remaining,
        })
    }

    pub fn charged_bytes(&self) -> usize {
        self.bytes
    }

    /// Restore into the exact same ordered group. No endpoint is rebound.
    pub fn restore(&self, nets: &[Arc<Net>]) -> NetResult<()> {
        self.restore_with(nets, || {})
    }

    /// After preflighting all identities and restoring the namespace data,
    /// commit the owning switch's prevalidated state before waking anyone.
    /// The callback must be infallible. No socket locks are held during it.
    pub fn restore_with(&self, nets: &[Arc<Net>], commit: impl FnOnce()) -> NetResult<()> {
        if self.networks.len() != nets.len()
            || self
                .networks
                .iter()
                .zip(nets)
                .any(|(a, b)| !a.ptr_eq(&Arc::downgrade(b)))
        {
            return Err(Errno::ESTALE);
        }
        let all = sockets(nets)?;
        if self.tcp.len() != all.tcp.len()
            || self.udp.len() != all.udp.len()
            || self
                .tcp
                .iter()
                .zip(&all.tcp)
                .any(|(image, s)| !image.matches(s))
            || self
                .udp
                .iter()
                .zip(&all.udp)
                .any(|(image, s)| !image.matches(s))
        {
            return Err(Errno::ESTALE);
        }
        let links = self
            .streams
            .iter()
            .map(|(weak, image)| {
                weak.upgrade()
                    .filter(|c| c.matches(image))
                    .ok_or(Errno::ESTALE)
            })
            .collect::<NetResult<Vec<_>>>()?;
        for (conn, (_, saved)) in links.iter().zip(&self.streams) {
            conn.rewind(saved);
        }
        for (socket, saved) in all.udp.iter().zip(&self.udp) {
            socket.rewind(saved);
        }
        let timers: Vec<_> = all
            .tcp
            .iter()
            .zip(&self.tcp)
            .filter_map(|(s, image)| s.rewind(image))
            .collect();
        commit();
        for (arm, pending) in timers {
            arm(pending);
        }
        for conn in links {
            conn.notify();
        }
        for socket in all.udp {
            socket.notify();
        }
        Ok(())
    }
}
