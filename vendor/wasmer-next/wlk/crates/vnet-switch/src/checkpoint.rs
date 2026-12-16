//! Rewind in-flight data on an isolated switch without replacing endpoints.
use super::{Datagram, Published, Stream, Switch, SwitchBackend, datagram};
use std::sync::{Arc, Weak};
use wlk_abi::Errno;
use wlk_vnet::{BackendStream, NamespaceQueues, Net, NetResult, PollMask};

#[derive(Default)]
struct Live {
    ports: Vec<Arc<SwitchBackend>>,
    networks: Vec<Arc<Net>>,
    listeners: Vec<Arc<Published>>,
    streams: Vec<Arc<Stream>>,
    datagrams: Vec<Arc<Datagram>>,
}

impl Live {
    fn collect(switch: &Switch) -> NetResult<Self> {
        let mut live = Self::default();
        // BTreeMap order is stable. Acquire only one inventory lock at a time.
        live.ports.extend(
            switch
                .ports
                .lock()
                .map_err(|_| Errno::EIO)?
                .values()
                .filter_map(Weak::upgrade),
        );
        for p in &live.ports {
            live.networks
                .extend(p.network.lock().map_err(|_| Errno::EIO)?.upgrade());
            let state = p.state.lock().map_err(|_| Errno::EIO)?;
            live.listeners
                .extend(state.listeners.values().filter_map(Weak::upgrade));
            live.datagrams
                .extend(state.datagrams.values().filter_map(Weak::upgrade));
            for lease in state.streams.values().filter_map(Weak::upgrade) {
                let stream = lease
                    .stream
                    .get()
                    .and_then(Weak::upgrade)
                    .ok_or(Errno::EBUSY)?;
                live.streams.push(stream);
            }
        }
        Ok(live)
    }
}

fn weak<T>(items: &[Arc<T>]) -> Vec<Weak<T>> {
    items.iter().map(Arc::downgrade).collect()
}

fn same<T>(saved: &[Weak<T>], live: &[Arc<T>]) -> bool {
    saved.len() == live.len()
        && saved
            .iter()
            .zip(live)
            .all(|(a, b)| a.ptr_eq(&Arc::downgrade(b)))
}

/// A process-local checkpoint of a fixed switch topology. Retaining this
/// image never extends a socket lifetime. Only the original switch can restore it.
pub struct SwitchCheckpoint {
    owner: Weak<Switch>,
    ports: Vec<Weak<SwitchBackend>>,
    listeners: Vec<Weak<Published>>,
    streams: Vec<Weak<Stream>>,
    datagrams: Vec<datagram::Saved>,
    namespaces: NamespaceQueues,
    bytes: usize,
}

impl SwitchCheckpoint {
    /// Total queued socket charges. Endpoint and index metadata are additional.
    pub fn charged_bytes(&self) -> usize {
        self.bytes
    }
}

impl Switch {
    /// Capture all active TCP/UDP queues. Stop guest execution, direct clients
    /// and timers first. Keep bindings, options and connections unchanged.
    /// Incomplete connections and unaccepted handshakes fail with EBUSY.
    pub fn checkpoint(self: &Arc<Self>, limit: usize) -> NetResult<SwitchCheckpoint> {
        let live = Live::collect(self)?;
        let mut remaining = limit;
        let datagrams = live
            .datagrams
            .iter()
            .map(|ep| datagram::Saved::capture(ep, &mut remaining))
            .collect::<NetResult<_>>()?;
        let pairs = live
            .streams
            .iter()
            .map(|s| Ok((s.clone() as Arc<dyn BackendStream>, s.accepted()?)))
            .collect::<NetResult<Vec<_>>>()?;
        let namespaces = NamespaceQueues::capture_with_links(&live.networks, &pairs, remaining)?;
        Ok(SwitchCheckpoint {
            owner: Arc::downgrade(self),
            ports: weak(&live.ports),
            listeners: weak(&live.listeners),
            streams: weak(&live.streams),
            datagrams,
            bytes: limit - remaining + namespaces.charged_bytes(),
            namespaces,
        })
    }

    /// Rewind a paused switch. All identities are checked before writing any
    /// queues. Waiters are notified only after the last queue is restored.
    pub fn restore(self: &Arc<Self>, image: &SwitchCheckpoint) -> NetResult<()> {
        self.restore_with(image, || {})
    }

    /// Commit previously staged environment state after network preflight and
    /// before notifying any waiters. The closure must not fail or perform I/O.
    pub fn restore_with(
        self: &Arc<Self>,
        image: &SwitchCheckpoint,
        commit: impl FnOnce(),
    ) -> NetResult<()> {
        if !image.owner.ptr_eq(&Arc::downgrade(self)) {
            return Err(Errno::ESTALE);
        }
        let live = Live::collect(self)?;
        if !same(&image.ports, &live.ports)
            || !same(&image.listeners, &live.listeners)
            || !same(&image.streams, &live.streams)
            || image.datagrams.len() != live.datagrams.len()
            || image
                .datagrams
                .iter()
                .zip(&live.datagrams)
                .any(|(s, ep)| !s.matches(ep))
        {
            return Err(Errno::ESTALE);
        }
        let mut wake = Vec::with_capacity(live.datagrams.len());
        image.namespaces.restore_with(&live.networks, || {
            for (s, ep) in image.datagrams.iter().zip(&live.datagrams) {
                wake.extend(s.rewind(ep));
            }
            commit();
        })?;
        for queue in wake {
            queue.wake(PollMask::empty());
        }
        Ok(())
    }
}
