//! The `routes` layer of a sandbox's network ([`crate::net::Network::route`]): a kernel
//! backend that wraps another, answers the DNS questions for the routed names with
//! addresses of its own, and serves the connections to those addresses with HTTP
//! ([`server`]). Everything else is the inner backend's, untouched.
//!
//! A routed name gets one address, which only this sandbox ever sees ([`Reserved`]). The
//! address stands for the name, so a connection to it on a port without a route goes on
//! to the inner backend under the name's real address: `https://name` still reaches the
//! real host when `http://name` is routed. A policy around the layer saw the name's
//! address here and not its real one, so such a connection is decided once more, by the
//! same lists, with the real one ([`RoutesLayer::new`]'s `onward`).

mod forward;
pub(super) mod server;

use super::policy_layer::reach_name;
use crate::{
    net::{Answer as Routed, RouteTable, normalize_name},
    service::Services,
};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    pin::pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};
use wasmer_package::http::HttpClient;
use wlk_abi::Errno;
use wlk_vnet::{
    Answer, Backend, BackendDatagram, BackendFrames, BackendStream, DatagramReadback,
    DatagramReadbackValue, Domain, Found, InboundSink, Lookup, LookupDone, LookupError,
    MemoryStream, NetworkPolicy, PendingStream, PolicyDirection, Publication, PublishedDatagram,
    QueuedError, StreamState,
};
use wlk_wait::{PollMask, PollTable, Pollable, WaitQueue};

/// How long a routed name's answer holds, in seconds. The address never changes, so this
/// only says how often a guest that honours it asks again.
const ROUTE_TTL: u32 = 60;

/// The names under `*.` patterns a layer gives addresses to at most: what a guest can make
/// a pattern remember. Names routed by name have theirs from the start, and do not count.
const ROUTED_NAMES: usize = 4096;

/// Hands out the addresses of a sandbox's routed names, from `250.0.0.0/15`: a block of
/// `240.0.0.0/4`, the addresses that were never assigned, so no public name has one of
/// them. (`198.18.0.0/15`, the block kept for tests, is where proxies that answer DNS
/// with made-up addresses take theirs from, and a developer's machine often runs one.)
/// One per sandbox, so the `routes` layers of one network never give out the same
/// address.
#[derive(Debug, Default)]
pub(crate) struct Reserved(AtomicU32);

impl Reserved {
    const FIRST: u32 = u32::from_be_bytes([250, 0, 0, 0]);
    /// The block's size in bits.
    const BITS: u32 = 17;
    /// The block's size, less its first and last address.
    const COUNT: u32 = (1 << Self::BITS) - 2;

    /// Whether `address` is in the block, given out or not.
    fn holds(address: IpAddr) -> bool {
        match address.to_canonical() {
            IpAddr::V4(address) => (u32::from(address) ^ Self::FIRST) >> Self::BITS == 0,
            IpAddr::V6(_) => false,
        }
    }

    /// The next address. Each layer asks for as many as it remembers names, so the count
    /// stays far from where it would wrap.
    fn next(&self) -> Option<Ipv4Addr> {
        let taken = self.0.fetch_add(1, Ordering::Relaxed);
        (taken < Self::COUNT).then(|| Ipv4Addr::from(Self::FIRST + taken + 1))
    }
}

/// Ends what a sandbox's layers run on the client's runtime, when the sandbox closes: the
/// connections its routes serve and the waits for its policies' functions. A function
/// that never answers would otherwise keep its connection, and the client's services
/// with it.
#[derive(Debug, Default)]
pub(crate) struct Stop {
    stopped: AtomicBool,
    changed: tokio::sync::Notify,
}

impl Stop {
    pub(crate) fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        self.changed.notify_waiters();
    }

    pub(super) async fn stopped(&self) {
        let mut changed = pin!(self.changed.notified());
        // Listening before the look, so a stop between the two is not missed.
        changed.as_mut().enable();
        if !self.stopped.load(Ordering::Acquire) {
            changed.await;
        }
    }
}

/// What a sandbox's `routes` layers share: its address block, its HTTP client, and where
/// their connections run and stop.
#[derive(Clone)]
pub(crate) struct RouteHost {
    pub(crate) addresses: Arc<Reserved>,
    /// The sandbox's own rules ([`crate::Sandbox::network_rules`]). The kernel asks them
    /// about the address a guest connects to, which for a routed name is the layer's, so
    /// the layer asks them about the real one a connection goes on to.
    pub(crate) rules: Option<Arc<dyn NetworkPolicy>>,
    pub(crate) http: Arc<dyn HttpClient + Send + Sync>,
    pub(crate) services: Services,
    pub(crate) stop: Arc<Stop>,
}

pub(crate) struct RoutesLayer {
    inner: Arc<dyn Backend>,
    /// Where a connection to a routed name goes on a port without a route.
    onward: Arc<dyn Backend>,
    names: Arc<Names>,
    host: RouteHost,
    /// Whether no other `routes` layer is between this one and the exit.
    innermost: bool,
}

impl RoutesLayer {
    /// The layer around `inner`. `onward` is `inner` with the policies that are around
    /// this layer around it, as layers of their own: it is asked for a routed name's real
    /// address and connects to it, so those policies decide that connection by the real
    /// name and address. `innermost` says that no other `routes` layer is inside `inner`,
    /// which makes this the layer that keeps the block's addresses out of the exit's
    /// answers.
    pub(crate) fn new(
        inner: Arc<dyn Backend>,
        onward: Arc<dyn Backend>,
        table: RouteTable,
        host: RouteHost,
        innermost: bool,
    ) -> Arc<Self> {
        // A name routed by name resolves whatever a guest asked before it.
        let routed: Vec<String> = table.names().map(str::to_owned).collect();
        let names = Names {
            table,
            addresses: host.addresses.clone(),
            by_name: routed.len(),
            known: Mutex::default(),
        };
        for name in routed {
            names.address(&name);
        }
        Arc::new(Self {
            inner,
            onward,
            names: Arc::new(names),
            host,
            innermost,
        })
    }

    /// Serves a connection to a route.
    fn serve(
        &self,
        name: String,
        peer: SocketAddr,
        answer: Routed,
        wq: WaitQueue,
    ) -> Result<Arc<dyn BackendStream>, Errno> {
        let queue = WaitQueue::new();
        // The layer is not told the guest's own address.
        let guest_address = SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0));
        let [guest, server] = MemoryStream::pair([guest_address, peer], [wq, queue.clone()]);
        let io = server::Io::new(server, queue);
        let route = server::Route {
            name,
            port: peer.port(),
            answer,
            http: self.host.http.clone(),
        };
        let stop = self.host.stop.clone();
        let connection = async move {
            futures::future::select(pin!(server::serve(io, route)), pin!(stop.stopped())).await;
            Ok(())
        };
        // A client that is closing serves nothing new.
        self.host
            .services
            .cleanup(connection)
            .map_err(|_| Errno::ECONNREFUSED)?;
        Ok(guest)
    }

    /// A connection to a routed name on a port without a route: it goes on to the
    /// address the inner network has for the name.
    fn onward(&self, name: String, peer: SocketAddr, wq: WaitQueue) -> Arc<dyn BackendStream> {
        // The socket sets its options on the stream it is given here, which is this one
        // until the real one exists.
        let pending = PendingStream::keeping_options(peer, wq.clone());
        let rules = self.host.rules.clone();
        if rules
            .as_ref()
            .is_some_and(|rules| !rules.allows_domain(&name))
        {
            pending.complete(Err(Errno::EPERM));
            return pending;
        }
        let (onward, stream, admitting) = (self.onward.clone(), pending.clone(), rules.clone());
        let admits = move |real| {
            admitting
                .as_ref()
                .is_none_or(|rules| rules.allows_socket(real, PolicyDirection::Outbound))
        };
        reach_name(
            &self.onward,
            rules,
            name,
            peer.port(),
            admits,
            move |real| {
                // A guest that gave the connection up meanwhile needs none made.
                if stream.state() == StreamState::Connecting {
                    stream.complete(real.and_then(|real| onward.connect(real, wq)));
                }
            },
        );
        pending
    }

    fn datagram_of(&self, inner: Arc<dyn BackendDatagram>) -> Arc<dyn BackendDatagram> {
        Arc::new(RoutedDatagram {
            inner,
            names: self.names.clone(),
        })
    }
}

/// The names a layer routes and the addresses it gave them.
struct Names {
    table: RouteTable,
    addresses: Arc<Reserved>,
    /// How many names the table routes by name.
    by_name: usize,
    known: Mutex<Known>,
}

#[derive(Default)]
struct Known {
    by_name: HashMap<String, Ipv4Addr>,
    by_address: HashMap<Ipv4Addr, String>,
}

impl Names {
    /// The address of `name` (lower case, no trailing dot), given now if it had none.
    /// `None` when the layer remembers as many names under patterns as it does, or the
    /// sandbox has no address left.
    fn address(&self, name: &str) -> Option<Ipv4Addr> {
        let mut known = self.known.lock().unwrap();
        if let Some(address) = known.by_name.get(name) {
            return Some(*address);
        }
        if known.by_name.len() >= self.by_name + ROUTED_NAMES {
            return None;
        }
        let address = self.addresses.next()?;
        known.by_name.insert(name.to_owned(), address);
        known.by_address.insert(address, name.to_owned());
        Some(address)
    }

    /// The name `address` was given to by this layer. An address outside the reserved
    /// block, which nearly every connection and datagram has, is answered without the lock.
    fn name_of(&self, address: IpAddr) -> Option<String> {
        if !Reserved::holds(address) {
            return None;
        }
        let IpAddr::V4(address) = address.to_canonical() else {
            return None;
        };
        self.known.lock().unwrap().by_address.get(&address).cloned()
    }
}

impl Backend for RoutesLayer {
    fn connect(&self, peer: SocketAddr, wq: WaitQueue) -> Result<Arc<dyn BackendStream>, Errno> {
        let Some(name) = self.names.name_of(peer.ip()) else {
            return self.inner.connect(peer, wq);
        };
        match self.names.table.find(&name, peer.port()).cloned() {
            Some(answer) => self.serve(name, peer, answer, wq),
            None => Ok(self.onward(name, peer, wq)),
        }
    }

    fn datagram(&self, domain: Domain, wq: WaitQueue) -> Result<Arc<dyn BackendDatagram>, Errno> {
        Ok(self.datagram_of(self.inner.datagram(domain, wq)?))
    }

    fn frames(&self, protocol: u16, wq: WaitQueue) -> Result<Arc<dyn BackendFrames>, Errno> {
        self.inner.frames(protocol, wq)
    }

    fn ping(&self, domain: Domain, wq: WaitQueue) -> Result<Arc<dyn BackendDatagram>, Errno> {
        self.inner.ping(domain, wq)
    }

    fn publish_datagram(&self, host: SocketAddr) -> Result<PublishedDatagram, std::io::Error> {
        let (inner, publication) = self.inner.publish_datagram(host)?;
        Ok((self.datagram_of(inner), publication))
    }

    fn publish(
        &self,
        host: SocketAddr,
        backlog: u32,
        sink: Arc<dyn InboundSink>,
    ) -> Result<Box<dyn Publication>, std::io::Error> {
        self.inner.publish(host, backlog, sink)
    }

    fn lookup(&self, lookup: Lookup, done: LookupDone) {
        match &lookup {
            Lookup::Name(name) => {
                if let Some(name) = normalize_name(name)
                    && self.names.table.routes_name(&name)
                {
                    return done(match self.names.address(&name) {
                        Some(address) => Ok(Found {
                            answer: Answer::Addrs {
                                canonical: name,
                                addrs: vec![address.into()],
                            },
                            ttl: ROUTE_TTL,
                        }),
                        None => Err(LookupError::Failed),
                    });
                }
            }
            Lookup::Addr(address) => {
                if let Some(name) = self.names.name_of(*address) {
                    return done(Ok(Found {
                        answer: Answer::Name(name),
                        ttl: ROUTE_TTL,
                    }));
                }
            }
            // Other kinds of records are the name's real ones.
            Lookup::Forward(_) => {}
        }
        if self.innermost {
            return self
                .inner
                .lookup(lookup, Box::new(|found| done(found.and_then(outside))));
        }
        self.inner.lookup(lookup, done);
    }
}

/// The exit's answer without the addresses of the block routed names have theirs from.
/// In this sandbox such an address means a routed name, whatever network the exit
/// reaches gives it to: left in, it would send the guest's connection for one name to
/// another name's route.
fn outside(mut found: Found) -> Result<Found, LookupError> {
    if let Answer::Addrs { addrs, .. } = &mut found.answer {
        let answered = addrs.len();
        addrs.retain(|address| !Reserved::holds(*address));
        if addrs.is_empty() && answered > 0 {
            return Err(LookupError::Failed);
        }
    }
    Ok(found)
}

/// The inner backend's datagram endpoint. A routed name's address is the layer's own and
/// answers no datagram, so one sent there fails at once and reaches no network, and a
/// program that tried HTTP/3 falls back to TCP.
struct RoutedDatagram {
    inner: Arc<dyn BackendDatagram>,
    names: Arc<Names>,
}

impl RoutedDatagram {
    fn routed(&self, peer: SocketAddr) -> bool {
        self.names.name_of(peer.ip()).is_some()
    }
}

impl Pollable for RoutedDatagram {
    fn poll(&self, table: Option<&mut PollTable<'_>>) -> PollMask {
        self.inner.poll(table)
    }
}

impl BackendDatagram for RoutedDatagram {
    fn send_to(&self, data: &[u8], to: SocketAddr) -> Result<usize, Errno> {
        if self.routed(to) {
            return Err(Errno::EHOSTUNREACH);
        }
        self.inner.send_to(data, to)
    }

    fn connect(&self, peer: Option<SocketAddr>) -> Result<(), Errno> {
        if peer.is_some_and(|peer| self.routed(peer)) {
            return Err(Errno::EHOSTUNREACH);
        }
        self.inner.connect(peer)
    }

    fn take_error(&self) -> Option<Errno> {
        self.inner.take_error()
    }

    fn recv_from(&self, buf: &mut [u8], peek: bool) -> Result<(usize, usize, SocketAddr), Errno> {
        self.inner.recv_from(buf, peek)
    }

    fn start_readback(
        &self,
        query: DatagramReadback,
        done: Box<dyn FnOnce(Result<DatagramReadbackValue, Errno>) + Send>,
    ) -> Option<Result<(), Errno>> {
        self.inner.start_readback(query, done)
    }

    fn input_len(&self) -> usize {
        self.inner.input_len()
    }

    fn set_option(&self, level: i32, name: i32, value: &[u8]) -> Result<(), Errno> {
        self.inner.set_option(level, name, value)
    }

    fn take_queued_error(&self) -> Option<QueuedError> {
        self.inner.take_queued_error()
    }

    fn attach(&self, wq: Option<WaitQueue>) -> Result<(), Errno> {
        self.inner.attach(wq)
    }
}

/// Where `offline()` sends what leaves the sandbox: nowhere. A layer needs a backend to
/// wrap, and around this one what the layers answer is all there is.
pub(crate) struct NoExit;

impl Backend for NoExit {
    fn connect(&self, _: SocketAddr, _: WaitQueue) -> Result<Arc<dyn BackendStream>, Errno> {
        Err(Errno::ENETUNREACH)
    }

    fn datagram(&self, _: Domain, _: WaitQueue) -> Result<Arc<dyn BackendDatagram>, Errno> {
        Err(Errno::ENETUNREACH)
    }

    fn publish(
        &self,
        _: SocketAddr,
        _: u32,
        _: Arc<dyn InboundSink>,
    ) -> Result<Box<dyn Publication>, std::io::Error> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    // No name exists but those a layer answers for.
    fn lookup(&self, lookup: Lookup, done: LookupDone) {
        done(Err(match lookup {
            Lookup::Name(_) | Lookup::Addr(_) => LookupError::NotFound { ttl: ROUTE_TTL },
            Lookup::Forward(_) => LookupError::Failed,
        }));
    }
}

#[cfg(test)]
mod tests;
