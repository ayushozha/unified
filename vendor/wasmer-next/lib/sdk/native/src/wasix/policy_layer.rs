//! The `policy` layer of a sandbox's network ([`crate::net::Policy`]): a kernel backend that
//! wraps another and decides each DNS question, connection and datagram before it. What it
//! passes is the inner backend's own stream or answer, so a passing layer costs one check.
//!
//! A name pattern speaks of connections to the addresses its names were answered with. The
//! layer learns those from the answers it passes back, and forgets each when the answer's
//! lifetime ends ([`Learned`]).
//!
//! What the lists leave open goes to the policy's functions, when it has them. One that
//! answers at once is called where the layer is asked. One that answers later is awaited
//! on the client's runtime ([`Decisions::later`]): a DNS question answers when it does, a
//! TCP connection is a stream that is connecting until then ([`PendingStream`]), and a UDP
//! flow holds its datagrams ([`Flows`]).
//!
//! A TCP connection to a port the policy sniffs is asked about with the host name the
//! guest writes first, and is open for the guest until then ([`sniff`]).

mod held;
mod names;
mod sniff;

use super::routes_layer::Stop;
use crate::{
    net::{
        Ask, ConnectVerdict, Connection, NameSource, Pattern, Question, ResolveVerdict, Rules,
        Scope, Transport, normalize_name,
    },
    service::Services,
};
use futures::{
    FutureExt,
    future::{BoxFuture, Either, select},
};
use std::{
    collections::HashMap,
    fmt::Write as _,
    net::{IpAddr, SocketAddr},
    panic::AssertUnwindSafe,
    pin::pin,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use wlk_abi::Errno;
use wlk_host::Host;
use wlk_vnet::{
    Answer, Backend, BackendDatagram, BackendFrames, BackendStream, DatagramReadback,
    DatagramReadbackValue, Domain, Found, InboundSink, Lookup, LookupDone, LookupError,
    NetworkPolicy, PendingStream, Publication, PublishedDatagram, QueuedError, StreamState,
};
use wlk_wait::{PollMask, PollTable, Pollable, WaitQueue};

/// The least time an address stays learned. A resolver reports how long its cached answer
/// still holds, which can be a second, and a program connects after it resolved, and again
/// when a connection drops, without asking twice.
const LEARNED_FLOOR: Duration = Duration::from_secs(60);

/// The addresses a layer remembers at most.
const LEARNED_ADDRESSES: usize = 4096;

/// How long the addresses a function answered a question with hold, in seconds: how often
/// a guest that honours it asks the function again.
const ANSWER_TTL: u32 = 60;

/// The datagrams a UDP flow holds at most while a function decides about it. More are
/// dropped, as a full queue drops them.
const HELD_DATAGRAMS: usize = 16;

/// The bytes one UDP socket holds at most for all its undecided flows. A guest chooses
/// how many flows it starts and how large its datagrams are, so their count alone would
/// let one socket hold a gigabyte.
const HELD_BYTES: usize = 256 * 1024;

/// The flows of one UDP socket a function's word is remembered for at most.
const FLOWS: usize = 1024;

/// The functions' words one layer awaits at most at a time. A guest asks as fast as it
/// likes and a function may take its whole time to answer, so without a bound the waits,
/// and the calls queued in the embedder's program, grow with what the guest sends. What
/// is asked beyond it fails as a network out of room does: `SERVFAIL` for a question,
/// `ENOBUFS` for a connection or a datagram.
const WAITS: usize = 4096;

/// Where a layer awaits the functions that answer later, and what ends their waits.
#[derive(Clone)]
pub(crate) struct Work {
    pub(crate) services: Services,
    /// Stopped when the sandbox closes.
    pub(crate) stop: Arc<Stop>,
    /// The sandbox's own rules (`Sandbox::network_rules`). The kernel asks them about the
    /// address a guest connects to, so the layer asks them about where a `connect`
    /// function sends a connection instead ([`Decisions::way`]).
    pub(crate) sandbox: Option<Arc<dyn NetworkPolicy>>,
}

pub(crate) struct PolicyLayer {
    inner: Arc<dyn Backend>,
    decisions: Arc<Decisions>,
}

impl PolicyLayer {
    pub(crate) fn new(inner: Arc<dyn Backend>, rules: Rules, work: Work) -> Arc<Self> {
        let names = rules
            .allow
            .iter()
            .flatten()
            .chain(&rules.deny)
            .any(Pattern::is_name);
        let learns = names || admits_addresses(&rules);
        Arc::new(Self {
            inner,
            decisions: Arc::new(Decisions {
                rules,
                learns,
                learned: Mutex::new(Learned::new(LEARNED_ADDRESSES)),
                named: Mutex::new(Named::new(LEARNED_ADDRESSES)),
                waits: Arc::new(tokio::sync::Semaphore::new(WAITS)),
                clock: work.services.host(),
                work,
            }),
        })
    }

    fn datagram_of(&self, inner: Arc<dyn BackendDatagram>) -> Arc<dyn BackendDatagram> {
        let flows = self.decisions.rules.connect.as_ref().map(|_| {
            Arc::new(Flows {
                inner: inner.clone(),
                backend: self.inner.clone(),
                table: Mutex::default(),
                watched: AtomicBool::new(false),
            })
        });
        Arc::new(PolicyDatagram {
            inner,
            decisions: self.decisions.clone(),
            flows,
        })
    }
}

/// Whether a name the `resolve` function admits stands for its addresses: where nothing
/// else would let a connection to them through, which is under an `allow` list and
/// without a `connect` function to ask.
fn admits_addresses(rules: &Rules) -> bool {
    rules.resolve.is_some() && rules.allow.is_some() && rules.connect.is_none()
}

struct Decisions {
    rules: Rules,
    /// Whether an address is ever learned: a list has a name pattern, or the `resolve`
    /// function admits addresses ([`admits_addresses`]). Otherwise a connection is
    /// decided by the lists alone.
    learns: bool,
    learned: Mutex<Learned>,
    /// Kept only for a `connect` function.
    named: Mutex<Named>,
    /// How many words of the functions are awaited now.
    waits: Arc<tokio::sync::Semaphore>,
    /// The client's host, whose monotonic clock times what is learned: every `now` and
    /// `until` below is a reading of it. A client on its embedder's runtime has no other
    /// clock.
    clock: Arc<dyn Host>,
    work: Work,
}

/// A place among the words a layer awaits ([`WAITS`]), given back when dropped.
type Turn = tokio::sync::OwnedSemaphorePermit;

/// What a policy's lists say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Listed {
    Denied,
    Allowed,
    /// No list decides: the function for it does, or the kind of policy it is
    /// ([`Decisions::open_passes`]).
    Open,
}

/// What the name patterns say about the addresses their names were answered with, each
/// until its answer's lifetime ends.
///
/// The table is bounded. When it is full it drops what has ended, then the address whose
/// admissions end soonest: connections to that one are refused until its name is asked
/// again. A refusal is never dropped before it ends. A table full of refusals takes no
/// more, and the name whose answer it could not record is then refused.
struct Learned {
    addresses: HashMap<IpAddr, Vec<Grant>>,
    capacity: usize,
}

/// One name pattern's word on an address: its transports and ports are admitted, or
/// refused (`deny`), until `until`.
struct Grant {
    scope: Scope,
    deny: bool,
    until: Duration,
}

impl Learned {
    fn new(capacity: usize) -> Self {
        Self {
            addresses: HashMap::new(),
            capacity,
        }
    }

    /// The patterns' words on `ip` that still hold at `now`.
    fn live(&self, ip: IpAddr, now: Duration) -> impl Iterator<Item = &Grant> {
        self.addresses
            .get(&ip)
            .into_iter()
            .flatten()
            .filter(move |grant| grant.until > now)
    }

    /// Records `grants` for `ip`. False when the table is full of refusals.
    fn record(
        &mut self,
        ip: IpAddr,
        grants: &[(Scope, bool)],
        until: Duration,
        now: Duration,
    ) -> bool {
        if !self.addresses.contains_key(&ip) && self.addresses.len() >= self.capacity {
            self.addresses.retain(|_, known| {
                known.retain(|grant| grant.until > now);
                !known.is_empty()
            });
            if self.addresses.len() >= self.capacity && !self.evict() {
                return false;
            }
        }
        let known = self.addresses.entry(ip).or_default();
        known.retain(|grant| grant.until > now);
        for &(scope, deny) in grants {
            match known
                .iter_mut()
                .find(|grant| grant.scope == scope && grant.deny == deny)
            {
                Some(grant) => grant.until = grant.until.max(until),
                None => known.push(Grant { scope, deny, until }),
            }
        }
        true
    }

    /// Drops the address whose admissions end soonest, among those with no refusal.
    fn evict(&mut self) -> bool {
        let ends = |known: &[Grant]| known.iter().map(|grant| grant.until).max();
        let soonest = self
            .addresses
            .iter()
            .filter(|(_, known)| known.iter().all(|grant| !grant.deny))
            .min_by_key(|(_, known)| ends(known))
            .map(|(ip, _)| *ip);
        soonest.is_some_and(|ip| self.addresses.remove(&ip).is_some())
    }
}

/// The names each address was answered for, until those answers' lifetimes end, the last
/// one answered last: the name a `connect` function is told a connection is for, and the
/// names a sniffed one is checked against ([`sniff`]). Bounded as [`Learned`] is, and to
/// [`NAMES_PER_ADDRESS`] names an address; a name that was dropped is one the function is
/// not told.
struct Named {
    names: HashMap<IpAddr, Vec<(String, Duration)>>,
    capacity: usize,
}

/// The names one address is remembered for at most. Behind a CDN many names share one.
const NAMES_PER_ADDRESS: usize = 16;

impl Named {
    fn new(capacity: usize) -> Self {
        Self {
            names: HashMap::new(),
            capacity,
        }
    }

    fn record(&mut self, ip: IpAddr, name: &str, until: Duration, now: Duration) {
        if !self.names.contains_key(&ip) && self.names.len() >= self.capacity {
            self.names.retain(|_, names| {
                names.retain(|(_, until)| *until > now);
                !names.is_empty()
            });
            if self.names.len() >= self.capacity {
                let ends =
                    |names: &Vec<(String, Duration)>| names.iter().map(|(_, until)| *until).max();
                let soonest = self.names.iter().min_by_key(|(_, names)| ends(names));
                if let Some(ip) = soonest.map(|(ip, _)| *ip) {
                    self.names.remove(&ip);
                }
            }
        }
        let names = self.names.entry(ip).or_default();
        names.retain(|(known, until)| known != name && *until > now);
        if names.len() >= NAMES_PER_ADDRESS {
            names.remove(0);
        }
        names.push((name.to_owned(), until));
    }

    /// The name `ip` was answered for last, while that answer holds.
    fn name(&self, ip: IpAddr, now: Duration) -> Option<String> {
        let names = self.names.get(&ip)?;
        let (name, _) = names.iter().rev().find(|(_, until)| *until > now)?;
        Some(name.clone())
    }

    /// Whether `ip` was answered for `name`, and that answer holds.
    fn answered(&self, ip: IpAddr, name: &str, now: Duration) -> bool {
        self.names.get(&ip).is_some_and(|names| {
            names
                .iter()
                .any(|(known, until)| known == name && *until > now)
        })
    }
}

impl Decisions {
    /// The time on the client's host clock.
    fn now(&self) -> Duration {
        self.clock.monotonic()
    }

    /// What the lists say about the question for `name`. A `deny` pattern with a transport
    /// or ports refuses connections, not the question.
    fn name(&self, name: &str) -> Listed {
        let denied =
            |pattern: &Pattern| pattern.scope.is_everything() && pattern.matches_name(name);
        if self.rules.deny.iter().any(denied) {
            return Listed::Denied;
        }
        let allowed = |pattern: &Pattern| pattern.matches_name(name);
        if self.rules.allow.iter().flatten().any(allowed) {
            Listed::Allowed
        } else {
            Listed::Open
        }
    }

    /// Where a connection or flow to `peer` goes after the `connect` function's `verdict`.
    /// Where the function sends it elsewhere, `deny` still holds, and the sandbox's own
    /// rules are asked, since the kernel asked them only about `peer`. A name is resolved
    /// and its address checked by [`reach`].
    fn way(&self, transport: Transport, peer: SocketAddr, verdict: ConnectVerdict) -> Way {
        let (host, port) = match verdict {
            ConnectVerdict::Pass => return Way::Address(peer),
            ConnectVerdict::Refuse => return Way::Refused,
            ConnectVerdict::To { host, port } => (host, port.unwrap_or(peer.port())),
        };
        let way = match host {
            None => Way::Address(SocketAddr::new(peer.ip(), port)),
            Some(host) => {
                let address = host
                    .strip_prefix('[')
                    .and_then(|host| host.strip_suffix(']'))
                    .unwrap_or(&host);
                match (address.parse::<IpAddr>(), normalize_name(&host)) {
                    (Ok(address), _) => Way::Address(SocketAddr::new(address, port)),
                    (Err(_), Some(name)) => Way::Name(name, port),
                    (Err(_), None) => Way::Refused,
                }
            }
        };
        let sandbox = self.work.sandbox.as_deref();
        match way {
            Way::Address(to)
                if canonical(to) != canonical(peer) && !self.reaches(transport, to) =>
            {
                Way::Refused
            }
            Way::Name(name, port)
                if self.rules.deny.iter().any(|pattern| {
                    pattern.matches_name(&name) && pattern.scope.covers(transport, port)
                }) || sandbox.is_some_and(|rules| !rules.allows_domain(&name)) =>
            {
                Way::Refused
            }
            way => way,
        }
    }

    /// Whether a connection the policy makes for the guest may go to `to`, an address the
    /// guest did not give: neither `deny` nor the sandbox's own rules refuse it.
    fn reaches(&self, transport: Transport, to: SocketAddr) -> bool {
        self.peer(transport, to, self.now()) != Listed::Denied
            && self
                .work
                .sandbox
                .as_ref()
                .is_none_or(|rules| rules.allows_socket(to, wlk_vnet::PolicyDirection::Outbound))
    }

    /// Whether this policy answered `name` with `ip`, and that answer holds: then a name the
    /// guest wrote stands for the address it connects to.
    fn answered(&self, ip: IpAddr, name: &str, now: Duration) -> bool {
        self.named
            .lock()
            .unwrap()
            .answered(ip.to_canonical(), name, now)
    }

    /// Whether what no list and no function decided goes to the inner backend: it does
    /// under a policy without an `allow` list.
    fn open_passes(&self) -> bool {
        self.rules.allow.is_none()
    }

    /// What the lists say about the question for the name of `ip`: they speak of it by
    /// the address.
    fn reverse(&self, ip: IpAddr, now: Duration) -> Listed {
        let ip = ip.to_canonical();
        let denied =
            |pattern: &Pattern| pattern.scope.is_everything() && pattern.matches_address(ip);
        if self.rules.deny.iter().any(denied) {
            return Listed::Denied;
        }
        let allowed = |pattern: &Pattern| pattern.matches_address(ip);
        let learned = || {
            let learned = self.learned.lock().unwrap();
            learned.live(ip, now).any(|grant| !grant.deny)
        };
        if self.rules.allow.iter().flatten().any(allowed) || (self.learns && learned()) {
            Listed::Allowed
        } else {
            Listed::Open
        }
    }

    /// Records what the name patterns say about the addresses `name` was answered with,
    /// for the `ttl` seconds the answer holds, and that they are admitted when the
    /// `resolve` function admitted the name (`admitted`). Every answer is recorded, so a
    /// name under a `*.` pattern and a name whose addresses change are covered. False when
    /// an address could not be recorded.
    fn learn(&self, name: &str, addrs: &[IpAddr], ttl: u32, admitted: bool, now: Duration) -> bool {
        let until = now + Duration::from_secs(ttl.into()).max(LEARNED_FLOOR);
        if self.rules.connect.is_some() {
            let mut named = self.named.lock().unwrap();
            for ip in addrs {
                named.record(ip.to_canonical(), name, until, now);
            }
        }
        if !self.learns {
            return true;
        }
        let named = |list: &[Pattern], deny: bool| -> Vec<(Scope, bool)> {
            list.iter()
                .filter(|pattern| pattern.is_name() && pattern.matches_name(name))
                .map(|pattern| (pattern.scope, deny))
                .collect()
        };
        let mut grants = named(self.rules.allow.as_deref().unwrap_or_default(), false);
        grants.extend(named(&self.rules.deny, true));
        if admitted && admits_addresses(&self.rules) {
            grants.push((Scope::EVERYTHING, false));
        }
        if grants.is_empty() {
            return true;
        }
        let mut learned = self.learned.lock().unwrap();
        addrs
            .iter()
            .all(|ip| learned.record(ip.to_canonical(), &grants, until, now))
    }

    /// What the lists say about a connection or datagram to `peer`.
    fn peer(&self, transport: Transport, peer: SocketAddr, now: Duration) -> Listed {
        let (ip, port) = (peer.ip().to_canonical(), peer.port());
        let listed = |pattern: &Pattern| {
            pattern.matches_address(ip) && pattern.scope.covers(transport, port)
        };
        if self.rules.deny.iter().any(listed) {
            return Listed::Denied;
        }
        let mut allowed = self
            .rules
            .allow
            .as_ref()
            .is_some_and(|allow| allow.iter().any(listed));
        if self.learns {
            let learned = self.learned.lock().unwrap();
            let said = |deny: bool| {
                learned
                    .live(ip, now)
                    .any(|grant| grant.deny == deny && grant.scope.covers(transport, port))
            };
            if said(true) {
                return Listed::Denied;
            }
            allowed = allowed || said(false);
        }
        if allowed {
            Listed::Allowed
        } else {
            Listed::Open
        }
    }

    /// The connection or flow to `peer`, as the `connect` function is asked about it.
    fn connection(&self, transport: Transport, peer: SocketAddr, now: Duration) -> Connection {
        let address = peer.ip().to_canonical();
        let name = self.named.lock().unwrap().name(address, now);
        Connection {
            transport,
            address,
            port: peer.port(),
            name_source: name.as_ref().map(|_| NameSource::Dns),
            name,
        }
    }

    /// A place for one more wait, unless the layer awaits as many words as it may.
    fn turn(&self) -> Option<Turn> {
        self.waits.clone().try_acquire_owned().ok()
    }

    /// Awaits a function's word on the client's runtime and gives it to `done`. `done` is
    /// given `refused` instead when the function panics, takes longer than the policy
    /// lets it, or the sandbox or the client closes first. A sandbox that has closed asks
    /// its functions nothing more.
    fn later<V: Send + 'static>(
        &self,
        turn: Turn,
        asked: impl FnOnce() -> BoxFuture<'static, V> + Send + 'static,
        refused: V,
        done: impl FnOnce(V) + Send + 'static,
    ) {
        let said = Said {
            done: Some(Box::new(done)),
            refused: Some(refused),
        };
        let over = self.work.services.sleep(self.rules.timeout);
        let stop = self.work.stop.clone();
        let wait = async move {
            let _turn = turn;
            let stopped = pin!(stop.stopped());
            // The function may panic before it has a future to return.
            if let Some(verdict) = word(async move { asked().await }, select(stopped, over)).await {
                said.say(verdict);
            }
            Ok(())
        };
        // A client that has stopped runs nothing more: the wait is dropped, which refuses.
        let _ = self.work.services.cleanup(wait);
    }
}

/// Where a function's word goes: to `done`, once. Dropped unsaid, it says `refused`, so
/// that whatever waits for the word never waits for good.
struct Said<V> {
    done: Option<Box<dyn FnOnce(V) + Send>>,
    refused: Option<V>,
}

impl<V> Said<V> {
    fn say(mut self, verdict: V) {
        if let Some(done) = self.done.take() {
            done(verdict);
        }
    }
}

impl<V> Drop for Said<V> {
    fn drop(&mut self) {
        if let (Some(done), Some(refused)) = (self.done.take(), self.refused.take()) {
            done(refused);
        }
    }
}

/// The word of a function that answers later, or `None` when it panics or `over` comes
/// first. `over` is looked at first, so the function is not called once it has come.
async fn word<V>(asked: impl Future<Output = V>, over: impl Future) -> Option<V> {
    match select(pin!(over), pin!(AssertUnwindSafe(asked).catch_unwind())).await {
        Either::Right((Ok(verdict), _)) => Some(verdict),
        _ => None,
    }
}

/// The word of a function that answers at once, or `refused` when it panics.
fn at_once<V>(refused: V, function: impl FnOnce() -> V) -> V {
    std::panic::catch_unwind(AssertUnwindSafe(function)).unwrap_or(refused)
}

/// Where a connection or flow goes after the `connect` function's word on it.
enum Way {
    Refused,
    Address(SocketAddr),
    /// To the address the inner backend has for this name, on this port.
    Name(String, u16),
}

/// Gives `done` the address on `port` to reach `name` at, where a layer connects for the
/// guest to a name the guest did not connect to: `backend` resolves it, and of its
/// addresses that `admits` an IPv4 one is taken when there is one, since that is what
/// every host has a way out for. `EHOSTUNREACH` when the name has no address, `EPERM`
/// when `admits` refuses every one. The sandbox's own `rules` are told the addresses.
pub(super) fn reach_name(
    backend: &Arc<dyn Backend>,
    rules: Option<Arc<dyn NetworkPolicy>>,
    name: String,
    port: u16,
    admits: impl Fn(SocketAddr) -> bool + Send + 'static,
    done: impl FnOnce(Result<SocketAddr, Errno>) + Send + 'static,
) {
    let asked = name.clone();
    backend.lookup(
        Lookup::Name(name),
        Box::new(move |found| {
            let addrs = match found {
                Ok(Found {
                    answer: Answer::Addrs { addrs, .. },
                    ..
                }) => addrs,
                _ => Vec::new(),
            };
            if addrs.is_empty() {
                return done(Err(Errno::EHOSTUNREACH));
            }
            if let Some(rules) = &rules {
                rules.resolved_domain(&asked, &addrs);
            }
            let admitted = |address: &&IpAddr| admits(SocketAddr::new(**address, port));
            let address = (addrs.iter().filter(&admitted))
                .find(|address| address.is_ipv4())
                .or_else(|| addrs.iter().find(&admitted));
            done(
                address
                    .map(|address| SocketAddr::new(*address, port))
                    .ok_or(Errno::EPERM),
            );
        }),
    );
}

/// [`reach_name`] where the `connect` function sent a connection or flow: through the
/// network under the policy, to an address that neither `deny` nor the sandbox's own
/// rules refuse ([`Decisions::reaches`]).
fn reach(
    decisions: &Arc<Decisions>,
    inner: &Arc<dyn Backend>,
    transport: Transport,
    name: String,
    port: u16,
    done: impl FnOnce(Result<SocketAddr, Errno>) + Send + 'static,
) {
    let rules = decisions.work.sandbox.clone();
    let decisions = decisions.clone();
    let admits = move |to| decisions.reaches(transport, to);
    reach_name(inner, rules, name, port, admits, done);
}

/// The stream a connection waits in, while its socket still has it and waits: a guest
/// that closed its socket dropped the stream, and one that shut it down ended the wait.
/// Either way it needs no connection made.
fn awaited(pending: &Weak<PendingStream>) -> Option<Arc<PendingStream>> {
    pending
        .upgrade()
        .filter(|pending| pending.state() == StreamState::Connecting)
}

/// Completes `pending` with a connection to `name` ([`reach`]).
fn connect_by_name(
    decisions: &Arc<Decisions>,
    inner: &Arc<dyn Backend>,
    pending: Weak<PendingStream>,
    name: String,
    port: u16,
    wq: WaitQueue,
) {
    let backend = inner.clone();
    reach(decisions, inner, Transport::Tcp, name, port, move |to| {
        if let Some(pending) = awaited(&pending) {
            pending.complete(to.and_then(|to| backend.connect(to, wq)));
        }
    });
}

/// The name a reverse question for `ip` asks about.
fn reverse_name(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, d] = ip.octets();
            format!("{d}.{c}.{b}.{a}.in-addr.arpa")
        }
        IpAddr::V6(ip) => {
            let mut name = String::with_capacity(72);
            for byte in ip.octets().iter().rev() {
                let _ = write!(name, "{:x}.{:x}.", byte & 0xf, byte >> 4);
            }
            name + "ip6.arpa"
        }
    }
}

/// `address` as two forms of one address compare equal.
fn canonical(address: SocketAddr) -> SocketAddr {
    SocketAddr::new(address.ip().to_canonical(), address.port())
}

/// Asks the inner backend, and learns from its answer what the lists say about the
/// addresses of `name`.
fn pass(
    inner: &Arc<dyn Backend>,
    decisions: Arc<Decisions>,
    lookup: Lookup,
    name: String,
    admitted: bool,
    done: LookupDone,
) {
    inner.lookup(
        lookup,
        Box::new(move |found| {
            if let Ok(Found {
                answer: Answer::Addrs { addrs, .. },
                ttl,
            }) = &found
                && !decisions.learn(&name, addrs, *ttl, admitted, decisions.now())
            {
                return done(Err(LookupError::Refused));
            }
            done(found);
        }),
    );
}

/// Answers a question the `resolve` function was asked about.
fn resolved(
    inner: &Arc<dyn Backend>,
    decisions: Arc<Decisions>,
    lookup: Lookup,
    name: String,
    verdict: ResolveVerdict,
    done: LookupDone,
) {
    match (verdict, &lookup) {
        (ResolveVerdict::Refuse, _) => done(Err(LookupError::Refused)),
        (ResolveVerdict::Answer(addrs), Lookup::Name(_)) => {
            if !decisions.learn(&name, &addrs, ANSWER_TTL, true, decisions.now()) {
                return done(Err(LookupError::Refused));
            }
            done(Ok(Found {
                answer: Answer::Addrs {
                    canonical: name,
                    addrs,
                },
                ttl: ANSWER_TTL,
            }));
        }
        // The function has the name's addresses. Its other records are the network's.
        (ResolveVerdict::Pass | ResolveVerdict::Answer(_), _) => {
            pass(inner, decisions, lookup, name, true, done);
        }
    }
}

/// The name a DNS query message asks about, as the lists compare it.
fn question_name(message: &[u8]) -> Option<String> {
    const HEADER: usize = 12;
    if message.len() < HEADER || u16::from_be_bytes([message[4], message[5]]) == 0 {
        return None;
    }
    let mut name = String::new();
    let mut at = HEADER;
    loop {
        let length = usize::from(*message.get(at)?);
        if length == 0 {
            break;
        }
        // A question's name is never compressed.
        if length > 63 {
            return None;
        }
        let label = message.get(at + 1..at + 1 + length)?;
        if !name.is_empty() {
            name.push('.');
        }
        name.push_str(std::str::from_utf8(label).ok()?);
        at += 1 + length;
    }
    normalize_name(&name)
}

impl Backend for PolicyLayer {
    fn connect(&self, peer: SocketAddr, wq: WaitQueue) -> Result<Arc<dyn BackendStream>, Errno> {
        let now = self.decisions.now();
        match self.decisions.peer(Transport::Tcp, peer, now) {
            Listed::Denied => return Err(Errno::EPERM),
            Listed::Allowed => return self.inner.connect(peer, wq),
            Listed::Open => {}
        }
        let Some(ask) = &self.decisions.rules.connect else {
            if self.decisions.open_passes() {
                return self.inner.connect(peer, wq);
            }
            return Err(Errno::EPERM);
        };
        if let Some(protocol) = self.decisions.rules.sniff.get(&peer.port()) {
            return sniff::hold(&self.inner, &self.decisions, peer, wq, *protocol);
        }
        let connection = self.decisions.connection(Transport::Tcp, peer, now);
        // The socket sets its options on the stream it is given here. Where that is not
        // the inner backend's own yet, it keeps them for that one.
        let waiting = || PendingStream::keeping_options(peer, wq.clone());
        match ask {
            Ask::Now(function) => {
                let verdict = at_once(ConnectVerdict::Refuse, || function(&connection));
                match self.decisions.way(Transport::Tcp, peer, verdict) {
                    Way::Refused => Err(Errno::EPERM),
                    Way::Address(to) => self.inner.connect(to, wq),
                    Way::Name(name, port) => {
                        let pending = waiting();
                        let stream = Arc::downgrade(&pending);
                        connect_by_name(&self.decisions, &self.inner, stream, name, port, wq);
                        Ok(pending)
                    }
                }
            }
            Ask::Later(function) => {
                let turn = self.decisions.turn().ok_or(Errno::ENOBUFS)?;
                let pending = waiting();
                // The socket has the stream, and the wait only looks for it: a socket that
                // closes drops it, and no connection is made for it then.
                let stream = Arc::downgrade(&pending);
                let (inner, function) = (self.inner.clone(), function.clone());
                let decisions = self.decisions.clone();
                self.decisions.later(
                    turn,
                    move || function(connection),
                    ConnectVerdict::Refuse,
                    move |verdict| {
                        let Some(pending) = awaited(&stream) else {
                            return;
                        };
                        match decisions.way(Transport::Tcp, peer, verdict) {
                            Way::Refused => pending.complete(Err(Errno::EPERM)),
                            Way::Address(to) => pending.complete(inner.connect(to, wq)),
                            Way::Name(name, port) => {
                                connect_by_name(&decisions, &inner, stream, name, port, wq);
                            }
                        }
                    },
                );
                Ok(pending)
            }
        }
    }

    fn datagram(&self, domain: Domain, wq: WaitQueue) -> Result<Arc<dyn BackendDatagram>, Errno> {
        Ok(self.datagram_of(self.inner.datagram(domain, wq)?))
    }

    // The lists speak of TCP and UDP, so nothing else leaves, as with the namespace's own
    // policy.
    fn frames(&self, _: u16, _: WaitQueue) -> Result<Arc<dyn BackendFrames>, Errno> {
        Err(Errno::EPERM)
    }

    fn ping(&self, _: Domain, _: WaitQueue) -> Result<Arc<dyn BackendDatagram>, Errno> {
        Err(Errno::EPERM)
    }

    // Publishing is the host reaching the guest, which a policy does not decide. What the
    // guest sends from a published UDP port is outbound, and decided.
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
        look_up(&self.inner, &self.decisions, lookup, done);
    }
}

/// Answers `lookup` as the policy decides: by its lists, then by its `resolve` function.
fn look_up(inner: &Arc<dyn Backend>, decisions: &Arc<Decisions>, lookup: Lookup, done: LookupDone) {
    let listed = |name: String| (decisions.name(&name), name);
    let asked = match &lookup {
        Lookup::Name(name) => normalize_name(name).map(listed),
        Lookup::Forward(message) => question_name(message).map(listed),
        // A reverse question is listed by its address, and is a question for a name
        // like any other to the function.
        Lookup::Addr(ip) => Some((decisions.reverse(*ip, decisions.now()), reverse_name(*ip))),
    };
    let Some((listed, name)) = asked else {
        return done(Err(LookupError::Refused));
    };
    let ask = match (listed, &decisions.rules.resolve) {
        (Listed::Denied, _) => return done(Err(LookupError::Refused)),
        (Listed::Open, Some(ask)) => ask,
        (Listed::Open, None) if !decisions.open_passes() => {
            return done(Err(LookupError::Refused));
        }
        (Listed::Allowed | Listed::Open, _) => {
            return pass(inner, decisions.clone(), lookup, name, false, done);
        }
    };
    let question = Question { name: name.clone() };
    match ask {
        Ask::Now(function) => {
            let verdict = at_once(ResolveVerdict::Refuse, || function(&question));
            resolved(inner, decisions.clone(), lookup, name, verdict, done);
        }
        Ask::Later(function) => {
            let Some(turn) = decisions.turn() else {
                return done(Err(LookupError::Failed));
            };
            let (inner, function) = (inner.clone(), function.clone());
            let learns = decisions.clone();
            decisions.later(
                turn,
                move || function(question),
                ResolveVerdict::Refuse,
                move |verdict| resolved(&inner, learns, lookup, name, verdict, done),
            );
        }
    }
}

/// What a `connect` function said about the flows of one UDP socket, a flow being what
/// the socket sends to one address and port. The function is asked once for each, at
/// its first datagram.
struct Flows {
    inner: Arc<dyn BackendDatagram>,
    /// Resolves the name a flow is sent on to.
    backend: Arc<dyn Backend>,
    table: Mutex<FlowTable>,
    /// Whether what arrives is looked at ([`Flows::arrival`]): a flow goes to another
    /// address than the guest sends to, or the socket is connected apart from the inner
    /// endpoint.
    watched: AtomicBool,
}

#[derive(Default)]
struct FlowTable {
    flows: HashMap<SocketAddr, Flow>,
    /// How many bytes the undecided flows hold ([`HELD_BYTES`]).
    held: usize,
    /// For each address a flow is sent on to, the address the guest sends to: where the
    /// guest is told the datagrams from there come from. When two flows are sent on to
    /// one address, it is the one decided last.
    seen_as: HashMap<SocketAddr, SocketAddr>,
    /// The flow the socket is connected to while the inner endpoint is not: one that is
    /// undecided, which the inner endpoint is connected to once it is decided, or one
    /// that was refused. Nothing was sent to it, so nothing that arrives meanwhile is
    /// from it, and a connected socket hears from its peer alone: all of it is dropped.
    apart: Option<SocketAddr>,
}

enum Flow {
    /// Undecided, with the datagrams held for it.
    Asked(Vec<Vec<u8>>),
    /// Goes to this address: the guest's own, or the one the function named.
    To(SocketAddr),
    Refused,
}

/// What becomes of a datagram.
enum Sending {
    To(SocketAddr),
    Refused,
    /// Held, or dropped, until the function has answered.
    Held,
    /// Nothing is known of the flow.
    Unasked,
}

impl Sending {
    /// Where the datagram goes now, or `None` when it does not yet.
    fn now(self) -> Result<Option<SocketAddr>, Errno> {
        match self {
            Self::To(target) => Ok(Some(target)),
            Self::Refused => Err(Errno::EPERM),
            Self::Held | Self::Unasked => Ok(None),
        }
    }
}

fn bytes(held: &[Vec<u8>]) -> usize {
    held.iter().map(Vec::len).sum()
}

impl FlowTable {
    /// Forgets what was decided when the table is full, so those flows are asked about
    /// again. False when it is full of undecided flows.
    fn has_room(&mut self) -> bool {
        if self.flows.len() >= FLOWS {
            // What is sent on elsewhere is kept the longest: what arrives from there is
            // told by it where the guest sent to.
            self.flows.retain(|to, flow| match flow {
                Flow::Asked(_) => true,
                Flow::To(target) => canonical(*target) != canonical(*to),
                Flow::Refused => false,
            });
            let flows = &self.flows;
            self.seen_as.retain(|_, to| flows.contains_key(to));
        }
        if self.flows.len() >= FLOWS {
            self.flows.retain(|_, flow| matches!(flow, Flow::Asked(_)));
            self.seen_as.clear();
        }
        self.flows.len() < FLOWS
    }

    /// Holds `data` for the undecided flow to `to`, when the flow and the socket have
    /// room for it. It is dropped otherwise.
    fn hold(&mut self, to: SocketAddr, data: &[u8]) {
        let Some(Flow::Asked(held)) = self.flows.get_mut(&to) else {
            return;
        };
        if held.len() < HELD_DATAGRAMS && self.held + data.len() <= HELD_BYTES {
            self.held += data.len();
            held.push(data.to_vec());
        }
    }

    /// What becomes of `data` for the flow to `to`, when something is known of the flow:
    /// an undecided flow holds it. With `connect`, the socket connects to the flow
    /// instead of sending.
    fn sending(&mut self, to: SocketAddr, data: Option<&[u8]>, connect: bool) -> Sending {
        match self.flows.get(&to) {
            Some(Flow::To(target)) => return Sending::To(*target),
            Some(Flow::Refused) => return Sending::Refused,
            Some(Flow::Asked(_)) => {}
            None => return Sending::Unasked,
        }
        if let Some(data) = data {
            self.hold(to, data);
        }
        if connect {
            self.apart = Some(to);
        }
        Sending::Held
    }
}

impl Flows {
    /// What becomes of `data` for the flow to `to`: see [`FlowTable::sending`].
    fn sending(&self, to: SocketAddr, data: Option<&[u8]>, connect: bool) -> Sending {
        let sending = self.table.lock().unwrap().sending(to, data, connect);
        if connect && matches!(sending, Sending::Held) {
            self.watched.store(true, Ordering::Release);
        }
        sending
    }

    /// Makes the flow to `to` one that waits for the function's word, with `data` held
    /// for it: the caller is to get the word. `Err` when it is not: another call asked
    /// first or the flow was decided meanwhile, which says what becomes of `data`, or the
    /// socket waits for as many words as it may, and `data` is dropped.
    fn ask(&self, to: SocketAddr, data: Option<&[u8]>, connect: bool) -> Result<(), Sending> {
        let mut table = self.table.lock().unwrap();
        // Looked at again under the lock the flow is made under: of two threads that
        // send to a new flow at once, one asks and the other's datagram is held.
        let known = table.sending(to, data, connect);
        let asks = matches!(known, Sending::Unasked) && table.has_room();
        if asks {
            table.flows.insert(to, Flow::Asked(Vec::new()));
            if let Some(data) = data {
                table.hold(to, data);
            }
        }
        if connect && matches!(known, Sending::Held | Sending::Unasked) {
            table.apart = Some(to);
            self.watched.store(true, Ordering::Release);
        }
        match known {
            Sending::Unasked if asks => Ok(()),
            Sending::Unasked => Err(Sending::Held),
            known => Err(known),
        }
    }

    /// The word on the flow to `to`: it goes to `target`, or is refused. Sends what was
    /// held for it.
    fn settle(&self, to: SocketAddr, target: Option<SocketAddr>) {
        let held = {
            let mut table = self.table.lock().unwrap();
            if !table.flows.contains_key(&to) && !table.has_room() {
                return;
            }
            let flow = target.map_or(Flow::Refused, Flow::To);
            let held = match table.flows.insert(to, flow) {
                Some(Flow::Asked(held)) => {
                    table.held -= bytes(&held);
                    held
                }
                _ => Vec::new(),
            };
            if let Some(target) = target {
                if canonical(target) != canonical(to) {
                    table.seen_as.insert(canonical(target), to);
                    self.watched.store(true, Ordering::Release);
                }
                // Connected under the lock: a socket that connects elsewhere meanwhile
                // takes `apart` back first, so its own connection is never undone by
                // this one. A refused flow leaves the socket apart.
                if table.apart.take_if(|flow| *flow == to).is_some() {
                    let _ = self.inner.connect(Some(target));
                }
            }
            held
        };
        let Some(target) = target else { return };
        for datagram in held {
            let _ = self.inner.send_to(&datagram, target);
        }
    }

    /// Forgets the flow, so that its next datagram asks again. A socket connected to it
    /// stays so, and is connected once the flow is decided.
    fn forget(&self, to: SocketAddr) {
        let mut table = self.table.lock().unwrap();
        if let Some(Flow::Asked(held)) = table.flows.remove(&to) {
            table.held -= bytes(&held);
        }
    }

    /// Sends the flow to `to` on to `name` ([`reach`]).
    fn by_name(
        self: Arc<Self>,
        decisions: &Arc<Decisions>,
        to: SocketAddr,
        name: String,
        port: u16,
    ) {
        let flows = Arc::downgrade(&self);
        reach(
            decisions,
            &self.backend,
            Transport::Udp,
            name,
            port,
            move |target| {
                let Some(flows) = flows.upgrade() else { return };
                match target {
                    Ok(target) => flows.settle(to, Some(target)),
                    Err(Errno::EPERM) => flows.settle(to, None),
                    // The name may have an address the next time.
                    Err(_) => flows.forget(to),
                }
            },
        );
    }

    /// Where the guest is told a datagram from `from` comes from, or `None` when it is
    /// not to have it: the socket is connected to a peer nothing was sent to yet.
    fn arrival(&self, from: SocketAddr) -> Option<SocketAddr> {
        if !self.watched.load(Ordering::Acquire) {
            return Some(from);
        }
        let table = self.table.lock().unwrap();
        if table.apart.is_some() {
            return None;
        }
        // The inner endpoint may tell an IPv4 sender in its IPv6 form.
        Some(table.seen_as.get(&canonical(from)).copied().unwrap_or(from))
    }

    /// The socket is connected as the inner endpoint is from now on, not apart from it.
    fn joined(&self) {
        self.table.lock().unwrap().apart = None;
    }

    /// Forgets every flow.
    fn reset(&self) {
        *self.table.lock().unwrap() = FlowTable::default();
    }
}

/// The inner backend's datagram endpoint, with each destination decided.
struct PolicyDatagram {
    inner: Arc<dyn BackendDatagram>,
    decisions: Arc<Decisions>,
    /// With a `connect` function only.
    flows: Option<Arc<Flows>>,
}

impl PolicyDatagram {
    /// Where the flow to `to` goes: `Ok(Some)` with the address, or `Ok(None)` when a
    /// function's word on it is awaited, and `data` is held for it. With `connect`, the
    /// socket connects to the flow instead of sending.
    fn flow(
        &self,
        to: SocketAddr,
        data: Option<&[u8]>,
        connect: bool,
    ) -> Result<Option<SocketAddr>, Errno> {
        let now = self.decisions.now();
        match self.decisions.peer(Transport::Udp, to, now) {
            Listed::Denied => return Err(Errno::EPERM),
            Listed::Allowed => return Ok(Some(to)),
            Listed::Open => {}
        }
        let (Some(flows), Some(ask)) = (&self.flows, &self.decisions.rules.connect) else {
            if self.decisions.open_passes() {
                return Ok(Some(to));
            }
            return Err(Errno::EPERM);
        };
        match flows.sending(to, data, connect) {
            Sending::Unasked => {}
            known => return known.now(),
        }
        let connection = self.decisions.connection(Transport::Udp, to, now);
        let function = match ask {
            Ask::Now(function) => {
                let verdict = at_once(ConnectVerdict::Refuse, || function(&connection));
                match self.decisions.way(Transport::Udp, to, verdict) {
                    Way::Refused => {
                        flows.settle(to, None);
                        return Err(Errno::EPERM);
                    }
                    Way::Address(target) => {
                        flows.settle(to, Some(target));
                        return Ok(Some(target));
                    }
                    Way::Name(name, port) => {
                        if let Err(known) = flows.ask(to, data, connect) {
                            return known.now();
                        }
                        flows.clone().by_name(&self.decisions, to, name, port);
                        return Ok(None);
                    }
                }
            }
            Ask::Later(function) => function.clone(),
        };
        // Before the flow waits, so that it never waits for a word nobody gets.
        let turn = self.decisions.turn().ok_or(Errno::ENOBUFS)?;
        if let Err(known) = flows.ask(to, data, connect) {
            return known.now();
        }
        let flows = Arc::downgrade(flows);
        let decisions = self.decisions.clone();
        self.decisions.later(
            turn,
            move || function(connection),
            ConnectVerdict::Refuse,
            move |verdict| {
                // A socket that closed meanwhile sends nothing.
                let Some(flows) = flows.upgrade() else { return };
                match decisions.way(Transport::Udp, to, verdict) {
                    Way::Refused => flows.settle(to, None),
                    Way::Address(target) => flows.settle(to, Some(target)),
                    Way::Name(name, port) => flows.by_name(&decisions, to, name, port),
                }
            },
        );
        Ok(None)
    }
}

impl Pollable for PolicyDatagram {
    fn poll(&self, table: Option<&mut PollTable<'_>>) -> PollMask {
        self.inner.poll(table)
    }
}

impl BackendDatagram for PolicyDatagram {
    fn send_to(&self, data: &[u8], to: SocketAddr) -> Result<usize, Errno> {
        match self.flow(to, Some(data), false)? {
            Some(target) => self.inner.send_to(data, target),
            // Sent, as far as the guest can tell, as a datagram a network drops is.
            None => Ok(data.len()),
        }
    }

    fn connect(&self, peer: Option<SocketAddr>) -> Result<(), Errno> {
        let target = match peer {
            Some(to) => match self.flow(to, None, true)? {
                Some(target) => Some(target),
                // Connected once the function has answered. Until then the socket is
                // apart from the inner endpoint, and what arrives there is kept from it.
                None => return Ok(()),
            },
            None => None,
        };
        // Before the inner endpoint is connected, so that the word on a flow the socket
        // waited to be connected to cannot undo this.
        if let Some(flows) = &self.flows {
            flows.joined();
        }
        self.inner.connect(target)
    }

    fn take_error(&self) -> Option<Errno> {
        self.inner.take_error()
    }

    fn recv_from(&self, buf: &mut [u8], peek: bool) -> Result<(usize, usize, SocketAddr), Errno> {
        loop {
            let (taken, length, from) = self.inner.recv_from(buf, peek)?;
            let Some(flows) = &self.flows else {
                return Ok((taken, length, from));
            };
            match flows.arrival(from) {
                Some(from) => return Ok((taken, length, from)),
                // Taken off, and the next one tried.
                None if peek => {
                    self.inner.recv_from(&mut [0], false)?;
                }
                None => {}
            }
        }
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

    // The endpoint starts afresh for the socket it is attached to.
    fn attach(&self, wq: Option<WaitQueue>) -> Result<(), Errno> {
        if let Some(flows) = &self.flows {
            flows.reset();
        }
        self.inner.attach(wq)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::Policy;
    use std::{collections::VecDeque, sync::atomic::AtomicUsize, time::Instant};

    /// A backend that answers names from a table and records what reaches it. `connect`
    /// fails with `ECONNABORTED`, which no layer returns, so a test tells "reached the
    /// inner backend" from "refused by the layer".
    #[derive(Default)]
    pub(super) struct Inner {
        names: Mutex<HashMap<String, Vec<IpAddr>>>,
        pub(super) asked: Mutex<Vec<Lookup>>,
        pub(super) connected: Mutex<Vec<SocketAddr>>,
        /// Whether `connect` makes a connection, and the other ends of those it made.
        pub(super) accepts: AtomicBool,
        pub(super) servers: Mutex<Vec<Arc<wlk_vnet::MemoryStream>>>,
        /// Whether `connect` begins a connection that waits, and those it began.
        pub(super) waits: AtomicBool,
        pub(super) waiting: Mutex<Vec<Arc<PendingStream>>>,
        sent: Arc<Mutex<Vec<SocketAddr>>>,
        /// What its datagram endpoints were connected to.
        joined: Arc<Mutex<Vec<Option<SocketAddr>>>>,
        /// Where the datagrams that arrived come from.
        arrives: Arc<Mutex<VecDeque<SocketAddr>>>,
    }

    impl Inner {
        pub(super) fn answer(&self, name: &str, addrs: &[&str]) {
            let addrs = addrs.iter().map(|ip| ip.parse().unwrap()).collect();
            self.names.lock().unwrap().insert(name.to_owned(), addrs);
        }

        /// A datagram arrives from `from` at its datagram endpoints.
        fn arrive(&self, from: &str) {
            self.arrives.lock().unwrap().push_back(peer(from));
        }
    }

    impl Backend for Inner {
        fn connect(
            &self,
            peer: SocketAddr,
            wq: WaitQueue,
        ) -> Result<Arc<dyn BackendStream>, Errno> {
            self.connected.lock().unwrap().push(peer);
            if self.waits.load(Ordering::Relaxed) {
                let waiting = PendingStream::new(peer, wq);
                self.waiting.lock().unwrap().push(waiting.clone());
                return Ok(waiting);
            }
            if !self.accepts.load(Ordering::Relaxed) {
                return Err(Errno::ECONNABORTED);
            }
            let local = SocketAddr::from(([0, 0, 0, 0], 0));
            let queues = [wq, WaitQueue::new()];
            let [stream, server] = wlk_vnet::MemoryStream::pair([local, peer], queues);
            self.servers.lock().unwrap().push(server);
            Ok(stream)
        }

        fn datagram(&self, _: Domain, _: WaitQueue) -> Result<Arc<dyn BackendDatagram>, Errno> {
            Ok(Arc::new(Endpoint {
                sent: self.sent.clone(),
                joined: self.joined.clone(),
                arrives: self.arrives.clone(),
            }))
        }

        fn publish(
            &self,
            _: SocketAddr,
            _: u32,
            _: Arc<dyn InboundSink>,
        ) -> Result<Box<dyn Publication>, std::io::Error> {
            Err(std::io::ErrorKind::Unsupported.into())
        }

        fn lookup(&self, lookup: Lookup, done: LookupDone) {
            self.asked.lock().unwrap().push(lookup.clone());
            let Lookup::Name(name) = lookup else {
                return done(Err(LookupError::Failed));
            };
            done(match self.names.lock().unwrap().get(&name) {
                Some(addrs) => Ok(Found {
                    answer: Answer::Addrs {
                        canonical: name,
                        addrs: addrs.clone(),
                    },
                    ttl: 30,
                }),
                None => Err(LookupError::NotFound { ttl: 5 }),
            });
        }
    }

    struct Endpoint {
        sent: Arc<Mutex<Vec<SocketAddr>>>,
        joined: Arc<Mutex<Vec<Option<SocketAddr>>>>,
        arrives: Arc<Mutex<VecDeque<SocketAddr>>>,
    }

    impl Pollable for Endpoint {
        fn poll(&self, _: Option<&mut PollTable<'_>>) -> PollMask {
            PollMask::OUT
        }
    }

    impl BackendDatagram for Endpoint {
        fn send_to(&self, data: &[u8], to: SocketAddr) -> Result<usize, Errno> {
            self.sent.lock().unwrap().push(to);
            Ok(data.len())
        }
        fn connect(&self, peer: Option<SocketAddr>) -> Result<(), Errno> {
            self.joined.lock().unwrap().push(peer);
            Ok(())
        }
        fn take_error(&self) -> Option<Errno> {
            None
        }
        fn recv_from(&self, _: &mut [u8], peek: bool) -> Result<(usize, usize, SocketAddr), Errno> {
            let mut arrives = self.arrives.lock().unwrap();
            let from = match peek {
                true => arrives.front().copied(),
                false => arrives.pop_front(),
            };
            from.map(|from| (0, 0, from)).ok_or(Errno::EAGAIN)
        }
        fn input_len(&self) -> usize {
            0
        }
    }

    fn layer(policy: Policy) -> (Arc<Inner>, Arc<PolicyLayer>) {
        let (inner, layer, _) = stoppable(policy);
        (inner, layer)
    }

    /// [`layer`], for where a local of that name is in the way.
    fn layer_of(policy: Policy) -> (Arc<Inner>, Arc<PolicyLayer>) {
        layer(policy)
    }

    /// A layer, and what stops its waits as a closing sandbox does. It sniffs no port:
    /// these tests are about connections that are decided before they are open, and the
    /// ones that are held have their own (`sniff.rs`).
    fn stoppable(policy: Policy) -> (Arc<Inner>, Arc<PolicyLayer>, Arc<Stop>) {
        built(policy, None, |rules| rules.sniff.clear())
    }

    /// A layer for `policy`, with its rules as `adjust` leaves them, in a sandbox with
    /// these rules of its own.
    pub(super) fn built(
        policy: Policy,
        sandbox: Option<Arc<dyn NetworkPolicy>>,
        adjust: impl FnOnce(&mut Rules),
    ) -> (Arc<Inner>, Arc<PolicyLayer>, Arc<Stop>) {
        let inner = Arc::new(Inner::default());
        let work = Work {
            services: Services::new().unwrap(),
            stop: Arc::default(),
            sandbox,
        };
        let stop = work.stop.clone();
        let mut rules = policy.compile().unwrap();
        adjust(&mut rules);
        let layer = PolicyLayer::new(inner.clone(), rules, work);
        (inner, layer, stop)
    }

    /// How long a test waits for what a function answers on the client's runtime.
    pub(super) const SOON: Duration = Duration::from_secs(10);

    pub(super) fn eventually(what: &str, ready: impl Fn() -> bool) {
        let deadline = Instant::now() + SOON;
        while !ready() {
            assert!(Instant::now() < deadline, "{what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub(super) fn resolve(layer: &PolicyLayer, lookup: Lookup) -> Result<Found, LookupError> {
        let (send, answer) = std::sync::mpsc::channel();
        layer.lookup(lookup, Box::new(move |found| send.send(found).unwrap()));
        answer.recv_timeout(SOON).expect("the lookup answered")
    }

    pub(super) fn name(layer: &PolicyLayer, name: &str) -> Result<Found, LookupError> {
        resolve(layer, Lookup::Name(name.to_owned()))
    }

    /// The errno of a TCP connection through the layer: `ECONNABORTED` once it reached the
    /// inner backend, `EPERM` when the layer refused it.
    fn tcp(layer: &PolicyLayer, peer: &str) -> Errno {
        ends(layer.connect(peer.parse().unwrap(), WaitQueue::new()))
    }

    /// The errno a connection ends with, once the layer has decided about it.
    fn ends(stream: Result<Arc<dyn BackendStream>, Errno>) -> Errno {
        let stream = match stream {
            Ok(stream) => stream,
            Err(errno) => return errno,
        };
        eventually("the connection was decided", || {
            stream.state() != StreamState::Connecting
        });
        stream
            .take_error()
            .expect("the inner backend never connects")
    }

    pub(super) fn peer(address: &str) -> SocketAddr {
        address.parse().unwrap()
    }

    const REACHED: Errno = Errno::ECONNABORTED;
    const REFUSED: Errno = Errno::EPERM;

    /// A DNS query message for `name`, of a type the DNS server forwards as it is.
    fn forwarded(name: &str) -> Lookup {
        let mut message = vec![0, 1, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in name.split('.') {
            message.push(label.len() as u8);
            message.extend_from_slice(label.as_bytes());
        }
        message.extend_from_slice(&[0, 0, 15, 0, 1]);
        Lookup::Forward(message)
    }

    #[test]
    fn an_allow_list_admits_its_names_their_addresses_and_its_addresses() {
        let (inner, layer) = layer(
            Policy::new()
                .allow([
                    "allowed.test:443",
                    "*.cdn.test",
                    "192.0.2.0/24:5432",
                    "udp://198.51.100.53:53",
                ])
                .deny(["private", "blocked.cdn.test"]),
        );
        inner.answer("allowed.test", &["203.0.113.10", "10.1.2.3"]);
        inner.answer("x.cdn.test", &["203.0.113.20"]);
        inner.answer("y.cdn.test", &["203.0.113.21"]);
        inner.answer("other.test", &["203.0.113.30"]);
        inner.answer("blocked.cdn.test", &["203.0.113.40"]);

        // Before its name is asked, an address is just an address the list does not have.
        assert_eq!(tcp(&layer, "203.0.113.10:443"), REFUSED);

        assert!(name(&layer, "allowed.test").is_ok());
        assert_eq!(tcp(&layer, "203.0.113.10:443"), REACHED);
        assert_eq!(tcp(&layer, "203.0.113.10:80"), REFUSED);
        // `deny` wins over the address an allowed name was answered with.
        assert_eq!(tcp(&layer, "10.1.2.3:443"), REFUSED);

        // A name's addresses change, and a second name under one `*.` pattern is as
        // allowed as the first.
        inner.answer("allowed.test", &["203.0.113.11"]);
        assert!(name(&layer, "allowed.test").is_ok());
        assert_eq!(tcp(&layer, "203.0.113.11:443"), REACHED);
        assert!(name(&layer, "x.cdn.test").is_ok());
        assert!(name(&layer, "y.cdn.test").is_ok());
        assert_eq!(tcp(&layer, "203.0.113.20:8080"), REACHED);
        assert_eq!(tcp(&layer, "203.0.113.21:8080"), REACHED);

        // Refused names never reach the resolver.
        let asked = inner.asked.lock().unwrap().len();
        assert_eq!(name(&layer, "other.test"), Err(LookupError::Refused));
        assert_eq!(name(&layer, "blocked.cdn.test"), Err(LookupError::Refused));
        assert_eq!(name(&layer, "cdn.test"), Err(LookupError::Refused));
        assert_eq!(
            resolve(&layer, forwarded("other.test")),
            Err(LookupError::Refused)
        );
        assert_eq!(inner.asked.lock().unwrap().len(), asked);
        assert_eq!(tcp(&layer, "203.0.113.30:443"), REFUSED);
        // A forwarded question about an allowed name goes through.
        assert_eq!(
            resolve(&layer, forwarded("Allowed.Test")),
            Err(LookupError::Failed)
        );

        // Address patterns need no question.
        assert_eq!(tcp(&layer, "192.0.2.7:5432"), REACHED);
        assert_eq!(tcp(&layer, "192.0.2.7:22"), REFUSED);
        assert_eq!(tcp(&layer, "198.51.100.53:53"), REFUSED);
        let udp = layer.datagram(Domain::Inet, WaitQueue::new()).unwrap();
        assert_eq!(
            udp.send_to(b"q", "198.51.100.53:53".parse().unwrap()),
            Ok(1)
        );
        assert_eq!(
            udp.send_to(b"q", "203.0.113.10:443".parse().unwrap()),
            Ok(1)
        );
        assert_eq!(
            udp.send_to(b"q", "8.8.8.8:53".parse().unwrap()),
            Err(REFUSED)
        );
        assert_eq!(
            udp.connect(Some("8.8.8.8:53".parse().unwrap())),
            Err(REFUSED)
        );
        assert_eq!(inner.sent.lock().unwrap().len(), 2);

        // Reverse questions follow the addresses.
        let reverse = |ip: &str| resolve(&layer, Lookup::Addr(ip.parse().unwrap()));
        assert_eq!(reverse("192.0.2.7"), Err(LookupError::Failed));
        assert_eq!(reverse("203.0.113.10"), Err(LookupError::Failed));
        assert_eq!(reverse("203.0.113.30"), Err(LookupError::Refused));

        assert_eq!(
            layer.ping(Domain::Inet, WaitQueue::new()).err(),
            Some(REFUSED)
        );
        assert_eq!(layer.frames(0, WaitQueue::new()).err(), Some(REFUSED));
    }

    #[test]
    fn a_deny_list_alone_refuses_what_it_names_and_passes_the_rest() {
        let (inner, layer) =
            layer(Policy::new().deny(["metadata.internal", "169.254.0.0/16", "mail.test:25"]));
        inner.answer("mail.test", &["203.0.113.50"]);
        inner.answer("anything.test", &["203.0.113.60"]);

        assert_eq!(name(&layer, "metadata.internal"), Err(LookupError::Refused));
        assert_eq!(tcp(&layer, "169.254.169.254:80"), REFUSED);

        assert!(name(&layer, "anything.test").is_ok());
        assert_eq!(tcp(&layer, "203.0.113.60:443"), REACHED);
        assert_eq!(tcp(&layer, "198.51.100.1:22"), REACHED);

        // A `deny` with ports lets the name resolve and refuses those ports on its addresses.
        assert!(name(&layer, "mail.test").is_ok());
        assert_eq!(tcp(&layer, "203.0.113.50:25"), REFUSED);
        assert_eq!(tcp(&layer, "203.0.113.50:443"), REACHED);
        assert_eq!(
            *inner.connected.lock().unwrap(),
            ["203.0.113.60:443", "198.51.100.1:22", "203.0.113.50:443"]
                .map(|peer| peer.parse::<SocketAddr>().unwrap())
        );
    }

    #[test]
    fn an_address_learned_twice_is_kept_once() {
        let (inner, layer) = layer(Policy::new().allow(["allowed.test:443"]));
        inner.answer("allowed.test", &["203.0.113.10", "::ffff:203.0.113.10"]);
        for _ in 0..3 {
            assert!(name(&layer, "allowed.test").is_ok());
        }
        let learned = layer.decisions.learned.lock().unwrap();
        assert_eq!(learned.addresses.len(), 1);
        assert_eq!(learned.addresses.values().next().unwrap().len(), 1);
    }

    #[test]
    fn a_learned_address_is_forgotten_when_its_answer_ends() {
        let (_, layer) = layer(
            Policy::new()
                .allow(["short.test", "long.test"])
                .deny(["long.test:25"]),
        );
        let decisions = &layer.decisions;
        let start = decisions.now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let short: IpAddr = "203.0.113.10".parse().unwrap();
        let long: IpAddr = "203.0.113.20".parse().unwrap();
        let tcp = |ip: IpAddr, port, at| {
            decisions.peer(Transport::Tcp, SocketAddr::new(ip, port), at) == Listed::Allowed
        };

        // An answer that holds for a second is kept for the floor, and one that holds
        // longer for as long as it says.
        assert!(decisions.learn("short.test", &[short], 1, false, start));
        assert!(decisions.learn("long.test", &[long], 300, false, start));
        assert!(tcp(short, 443, after(59)));
        assert!(!tcp(short, 443, after(60)));
        assert!(tcp(long, 443, after(299)));
        assert!(!tcp(long, 25, after(299)));
        assert!(!tcp(long, 443, after(300)));
        assert_eq!(decisions.reverse(long, after(299)), Listed::Allowed);
        assert_eq!(decisions.reverse(long, after(300)), Listed::Open);

        // Asking again keeps the address for the new answer's time, and never for less
        // than it already had.
        assert!(decisions.learn("short.test", &[short], 1, false, after(30)));
        assert!(tcp(short, 443, after(89)));
        assert!(!tcp(short, 443, after(90)));
        assert!(decisions.learn("long.test", &[long], 1, false, after(10)));
        assert!(tcp(long, 443, after(299)));
    }

    #[test]
    fn a_full_table_drops_admissions_and_never_a_refusal() {
        let start = Duration::from_secs(1);
        let after = |seconds| start + Duration::from_secs(seconds);
        let ip = |last: u8| IpAddr::from([203, 0, 113, last]);
        let scope = Policy::new()
            .allow(["a.test"])
            .compile()
            .unwrap()
            .allow
            .unwrap()[0]
            .scope;
        let (allow, deny) = ([(scope, false)], [(scope, true)]);
        let holds = |learned: &Learned, last, at| learned.live(ip(last), at).next().is_some();

        // What has ended goes first.
        let mut learned = Learned::new(2);
        assert!(learned.record(ip(1), &allow, after(10), start));
        assert!(learned.record(ip(2), &allow, after(100), start));
        assert!(learned.record(ip(3), &allow, after(100), after(20)));
        assert_eq!(learned.addresses.len(), 2);
        assert!(holds(&learned, 2, after(20)) && holds(&learned, 3, after(20)));

        // Then the admission that ends soonest, and a refusal stays.
        let mut learned = Learned::new(2);
        assert!(learned.record(ip(1), &deny, after(10), start));
        assert!(learned.record(ip(2), &allow, after(100), start));
        assert!(learned.record(ip(3), &allow, after(50), start));
        assert!(holds(&learned, 1, start) && holds(&learned, 3, start));
        assert!(!holds(&learned, 2, start));

        // A table of refusals takes no more, and an address it has is still updated.
        assert!(learned.record(ip(4), &deny, after(50), start));
        assert!(!learned.record(ip(5), &allow, after(50), start));
        assert!(learned.record(ip(4), &allow, after(50), start));
        assert_eq!(learned.addresses.len(), 2);
    }

    #[test]
    fn a_name_whose_answer_cannot_be_recorded_is_refused() {
        let (inner, layer) = layer(Policy::new().deny(["*.mail.test:25"]));
        inner.answer("full.mail.test", &["203.0.113.99"]);
        let scope = layer.decisions.rules.deny[0].scope;
        let now = layer.decisions.now();
        let until = now + Duration::from_secs(3600);
        {
            let mut learned = layer.decisions.learned.lock().unwrap();
            for index in 0..u32::try_from(LEARNED_ADDRESSES).unwrap() {
                let ip = IpAddr::from((0x0a00_0000 + index).to_be_bytes());
                assert!(learned.record(ip, &[(scope, true)], until, now));
            }
        }
        assert_eq!(name(&layer, "full.mail.test"), Err(LookupError::Refused));
        // A name no name pattern speaks of needs no room.
        inner.answer("other.test", &["203.0.113.98"]);
        assert!(name(&layer, "other.test").is_ok());
    }
    /// What a function was asked about, recorded.
    pub(super) type Asked<Q> = Arc<Mutex<Vec<Q>>>;

    #[test]
    fn a_function_is_asked_only_about_what_the_lists_leave_open() {
        let (questions, connections) = (Asked::<Question>::default(), Asked::default());
        let (asked, connected) = (questions.clone(), connections.clone());
        let (inner, layer) = layer(
            Policy::new()
                .allow(["allowed.test", "192.0.2.0/24"])
                .deny(["denied.test", "198.51.100.0/24"])
                .on_resolve(move |question| {
                    asked.lock().unwrap().push(question.clone());
                    question.name == "open.test"
                })
                .on_connect(move |connection| {
                    connected.lock().unwrap().push(connection.clone());
                    connection.port == 443
                }),
        );
        for name in ["allowed.test", "denied.test", "Open.Test.", "other.test"] {
            inner.answer(name, &["203.0.113.1"]);
        }

        assert!(name(&layer, "allowed.test").is_ok());
        assert_eq!(name(&layer, "denied.test"), Err(LookupError::Refused));
        assert!(questions.lock().unwrap().is_empty());
        assert!(name(&layer, "Open.Test.").is_ok());
        assert_eq!(name(&layer, "other.test"), Err(LookupError::Refused));
        assert_eq!(
            resolve(&layer, forwarded("other.test")),
            Err(LookupError::Refused)
        );
        let names: Vec<String> = questions
            .lock()
            .unwrap()
            .drain(..)
            .map(|question| question.name)
            .collect();
        assert_eq!(names, ["open.test", "other.test", "other.test"]);
        // A refused name never reaches the resolver.
        assert_eq!(inner.asked.lock().unwrap().len(), 2);

        assert_eq!(tcp(&layer, "192.0.2.1:80"), REACHED);
        assert_eq!(tcp(&layer, "198.51.100.1:443"), REFUSED);
        // The address an allowed name was answered with is the list's too.
        assert_eq!(tcp(&layer, "203.0.113.1:80"), REACHED);
        assert!(connections.lock().unwrap().is_empty());
        assert_eq!(tcp(&layer, "203.0.113.9:443"), REACHED);
        assert_eq!(tcp(&layer, "203.0.113.9:80"), REFUSED);
        let udp = layer.datagram(Domain::Inet, WaitQueue::new()).unwrap();
        assert_eq!(udp.send_to(b"q", peer("203.0.113.9:443")), Ok(1));
        assert_eq!(udp.send_to(b"q", peer("203.0.113.9:53")), Err(REFUSED));
        let seen: Vec<(Transport, IpAddr, u16, Option<String>)> = connections
            .lock()
            .unwrap()
            .iter()
            .map(|c| (c.transport, c.address, c.port, c.name.clone()))
            .collect();
        let ip: IpAddr = "203.0.113.9".parse().unwrap();
        assert_eq!(
            seen,
            [
                (Transport::Tcp, ip, 443, None),
                (Transport::Tcp, ip, 80, None),
                (Transport::Udp, ip, 443, None),
                (Transport::Udp, ip, 53, None),
            ]
        );
    }

    #[test]
    fn without_lists_a_function_decides_everything() {
        let (inner, layer) = layer(
            Policy::new()
                .on_resolve(|question| question.name != "refused.test")
                .on_connect(|connection| connection.name.as_deref() == Some("named.test")),
        );
        inner.answer("named.test", &["203.0.113.1", "2001:db8::1"]);
        inner.answer("refused.test", &["203.0.113.2"]);

        assert_eq!(name(&layer, "refused.test"), Err(LookupError::Refused));
        // An address is no name until the guest was answered with it.
        assert_eq!(tcp(&layer, "203.0.113.1:443"), REFUSED);
        assert!(name(&layer, "named.test").is_ok());
        assert_eq!(tcp(&layer, "203.0.113.1:443"), REACHED);
        assert_eq!(tcp(&layer, "[2001:db8::1]:443"), REACHED);
        assert_eq!(tcp(&layer, "203.0.113.2:443"), REFUSED);
    }

    #[test]
    fn a_reverse_question_is_asked_of_the_function_by_its_name() {
        let questions = Asked::<Question>::default();
        let asked = questions.clone();
        let (inner, layer) = layer(
            Policy::new()
                .allow(["192.0.2.0/24"])
                .deny(["198.51.100.0/24"])
                .on_resolve(move |question| {
                    asked.lock().unwrap().push(question.clone());
                    question.name.ends_with(".in-addr.arpa")
                }),
        );
        let reverse = |ip: &str| resolve(&layer, Lookup::Addr(ip.parse().unwrap()));
        // The stand-in knows no address's name: `Failed` is its answer, and says the
        // question reached it.
        let reached = Err(LookupError::Failed);

        // The lists speak of the address, and what they decide is not asked.
        assert_eq!(reverse("192.0.2.7"), reached);
        assert_eq!(reverse("::ffff:192.0.2.7"), reached);
        assert_eq!(reverse("198.51.100.7"), Err(LookupError::Refused));
        assert!(questions.lock().unwrap().is_empty());
        assert_eq!(inner.asked.lock().unwrap().len(), 2);

        // What they leave open is a question for a name, like any other.
        assert_eq!(reverse("203.0.113.9"), reached);
        assert_eq!(reverse("2001:db8::ab"), Err(LookupError::Refused));
        let names: Vec<String> = questions
            .lock()
            .unwrap()
            .drain(..)
            .map(|question| question.name)
            .collect();
        assert_eq!(
            names,
            [
                "9.113.0.203.in-addr.arpa",
                "b.a.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.8.b.d.0.1.0.0.2.ip6.arpa"
            ]
        );
        assert_eq!(inner.asked.lock().unwrap().len(), 3);

        // A function that refuses every question lets no address's name be asked for.
        let (inner, layer) = layer_of(Policy::new().on_resolve(|_| false));
        assert_eq!(
            resolve(&layer, Lookup::Addr("203.0.113.9".parse().unwrap())),
            Err(LookupError::Refused)
        );
        assert!(inner.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn a_connection_is_told_the_name_its_address_was_answered_for() {
        let connections = Asked::<Connection>::default();
        let connected = connections.clone();
        let (inner, layer) = layer(Policy::new().on_connect(move |connection| {
            connected.lock().unwrap().push(connection.clone());
            true
        }));
        inner.answer("first.test", &["203.0.113.1"]);
        inner.answer("second.test", &["203.0.113.1", "::ffff:203.0.113.2"]);
        let told = |address: &str| {
            assert_eq!(tcp(&layer, address), REACHED);
            let connection = connections.lock().unwrap().pop().unwrap();
            (connection.name, connection.name_source)
        };

        assert_eq!(told("203.0.113.1:443"), (None, None));
        assert!(name(&layer, "first.test").is_ok());
        assert_eq!(
            told("203.0.113.1:443"),
            (Some("first.test".into()), Some(NameSource::Dns))
        );
        // The name asked last, and an IPv4 address however it is written.
        assert!(name(&layer, "second.test").is_ok());
        assert_eq!(told("203.0.113.1:443").0.as_deref(), Some("second.test"));
        assert_eq!(
            told("[::ffff:203.0.113.2]:443").0.as_deref(),
            Some("second.test")
        );
        assert_eq!(told("203.0.113.2:443").0.as_deref(), Some("second.test"));

        // Until the answer's lifetime ends, which is never less than the floor.
        let decisions = &layer.decisions;
        let start = decisions.now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let ip: IpAddr = "203.0.113.50".parse().unwrap();
        assert!(decisions.learn("brief.test", &[ip], 1, false, start));
        let named = |seconds| {
            let peer = SocketAddr::new(ip, 443);
            decisions.connection(Transport::Tcp, peer, at(seconds)).name
        };
        assert_eq!(named(59).as_deref(), Some("brief.test"));
        assert_eq!(named(60), None);
    }

    #[test]
    fn a_name_the_resolve_function_admits_is_allowed_to_connect() {
        let (inner, layer) = layer(
            Policy::new()
                .allow(["192.0.2.0/24"])
                .deny(["private", "mail.test:25"])
                .on_resolve(|question| question.name.ends_with(".test")),
        );
        inner.answer("admitted.test", &["203.0.113.1", "10.0.0.1"]);
        inner.answer("mail.test", &["203.0.113.2"]);
        inner.answer("other.example", &["203.0.113.3"]);

        assert_eq!(tcp(&layer, "203.0.113.1:443"), REFUSED);
        assert!(name(&layer, "admitted.test").is_ok());
        assert_eq!(tcp(&layer, "203.0.113.1:443"), REACHED);
        assert_eq!(tcp(&layer, "203.0.113.1:8080"), REACHED);
        let udp = layer.datagram(Domain::Inet, WaitQueue::new()).unwrap();
        assert_eq!(udp.send_to(b"q", peer("203.0.113.1:53")), Ok(1));
        // A function cannot undo a list.
        assert_eq!(tcp(&layer, "10.0.0.1:443"), REFUSED);
        assert!(name(&layer, "mail.test").is_ok());
        assert_eq!(tcp(&layer, "203.0.113.2:25"), REFUSED);
        assert_eq!(tcp(&layer, "203.0.113.2:587"), REACHED);
        // What it refused stays outside the list.
        assert_eq!(name(&layer, "other.example"), Err(LookupError::Refused));
        assert_eq!(tcp(&layer, "203.0.113.3:443"), REFUSED);
        let reverse = |ip: &str| resolve(&layer, Lookup::Addr(ip.parse().unwrap()));
        assert_eq!(reverse("203.0.113.1"), Err(LookupError::Failed));
        assert_eq!(reverse("203.0.113.3"), Err(LookupError::Refused));
    }

    #[test]
    fn a_connect_function_decides_the_connections_of_an_admitted_name() {
        let (inner, layer) = layer(
            Policy::new()
                .allow(["192.0.2.1"])
                .on_resolve(|_| true)
                .on_connect(|connection| connection.port == 443),
        );
        inner.answer("admitted.test", &["203.0.113.1"]);
        assert!(name(&layer, "admitted.test").is_ok());
        assert_eq!(tcp(&layer, "203.0.113.1:443"), REACHED);
        assert_eq!(tcp(&layer, "203.0.113.1:80"), REFUSED);
    }

    #[test]
    fn a_resolve_function_answers_with_addresses_of_its_own() {
        let answer: Vec<IpAddr> = vec!["10.0.0.5".parse().unwrap(), "fd00::5".parse().unwrap()];
        let given = answer.clone();
        let (inner, layer) = layer(Policy::new().allow(["192.0.2.1"]).on_resolve(
            move |question| match question.name.as_str() {
                "db.internal" => ResolveVerdict::Answer(given.clone()),
                "empty.internal" => ResolveVerdict::Answer(Vec::new()),
                _ => ResolveVerdict::Refuse,
            },
        ));
        assert_eq!(
            name(&layer, "db.internal"),
            Ok(Found {
                answer: Answer::Addrs {
                    canonical: "db.internal".into(),
                    addrs: answer,
                },
                ttl: ANSWER_TTL,
            })
        );
        // The name exists and has no address.
        assert_eq!(
            name(&layer, "empty.internal"),
            Ok(Found {
                answer: Answer::Addrs {
                    canonical: "empty.internal".into(),
                    addrs: Vec::new(),
                },
                ttl: ANSWER_TTL,
            })
        );
        assert!(inner.asked.lock().unwrap().is_empty());
        assert_eq!(tcp(&layer, "10.0.0.5:5432"), REACHED);
        assert_eq!(tcp(&layer, "[fd00::5]:5432"), REACHED);
        assert_eq!(tcp(&layer, "10.0.0.6:5432"), REFUSED);
        // Its other records are the network's.
        assert_eq!(
            resolve(&layer, forwarded("db.internal")),
            Err(LookupError::Failed)
        );
        assert_eq!(inner.asked.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_connect_function_sends_a_connection_somewhere_else() {
        let (inner, layer) = layer(
            Policy::new()
                .deny([
                    "203.0.113.9",
                    "blocked.test",
                    "198.51.100.1:8031",
                    "loopback",
                ])
                .on_connect(|connection| match connection.port {
                    25 => ConnectVerdict::to("203.0.113.10", 2525),
                    26 => ConnectVerdict::host("Relay.Test."),
                    27 => ConnectVerdict::port(8027),
                    28 => ConnectVerdict::host("[2001:db8::7]"),
                    29 => ConnectVerdict::host("not a host"),
                    30 => ConnectVerdict::host("nowhere.test"),
                    // What `deny` refuses stays refused wherever a function sends it.
                    31 => ConnectVerdict::to("203.0.113.9", 31),
                    32 => ConnectVerdict::host("blocked.test"),
                    33 => ConnectVerdict::port(8031),
                    34 => ConnectVerdict::host("rebound.test"),
                    _ => ConnectVerdict::Pass,
                }),
        );
        inner.answer("relay.test", &["2001:db8::1", "203.0.113.77"]);
        inner.answer("rebound.test", &["127.0.0.1"]);
        let reached = |port: u16| {
            let errno = tcp(&layer, &format!("198.51.100.1:{port}"));
            (errno, inner.connected.lock().unwrap().pop())
        };
        assert_eq!(reached(25), (REACHED, Some(peer("203.0.113.10:2525"))));
        assert_eq!(reached(26), (REACHED, Some(peer("203.0.113.77:26"))));
        assert_eq!(reached(27), (REACHED, Some(peer("198.51.100.1:8027"))));
        assert_eq!(reached(28), (REACHED, Some(peer("[2001:db8::7]:28"))));
        assert_eq!(reached(29), (REFUSED, None));
        assert_eq!(reached(30), (Errno::EHOSTUNREACH, None));
        assert_eq!(reached(31), (REFUSED, None));
        assert_eq!(reached(32), (REFUSED, None));
        assert_eq!(reached(33), (REFUSED, None));
        assert_eq!(reached(34), (REFUSED, None));
        assert_eq!(reached(443), (REACHED, Some(peer("198.51.100.1:443"))));
        // The name is the inner backend's to resolve, not the policy's. A denied name is
        // not resolved.
        assert_eq!(
            *inner.asked.lock().unwrap(),
            [
                Lookup::Name("relay.test".into()),
                Lookup::Name("nowhere.test".into()),
                Lookup::Name("rebound.test".into())
            ]
        );
    }

    /// Lets the calls of a [`gated`] function answer, one for each time it is opened.
    pub(super) struct Gate(Arc<tokio::sync::Semaphore>);

    impl Gate {
        pub(super) fn open(&self) {
            self.0.add_permits(1);
        }
    }

    /// A function that answers `verdict` when its gate is opened.
    pub(super) fn gated<Q: Send + 'static, V: Clone + Send + Sync + 'static>(
        verdict: V,
    ) -> (
        Gate,
        impl Fn(Q) -> BoxFuture<'static, V> + Send + Sync + 'static,
    ) {
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let waits = gate.clone();
        let function = move |_| {
            let (waits, verdict) = (waits.clone(), verdict.clone());
            Box::pin(async move {
                waits.acquire().await.unwrap().forget();
                verdict
            }) as BoxFuture<'static, V>
        };
        (Gate(gate), function)
    }

    #[test]
    fn a_connection_is_connecting_while_a_function_decides() {
        for (verdict, ends_with, reaches) in [
            (ConnectVerdict::Pass, REACHED, Some("198.51.100.1:443")),
            (ConnectVerdict::Refuse, REFUSED, None),
            (
                ConnectVerdict::to("relay.test", 3128),
                REACHED,
                Some("203.0.113.77:3128"),
            ),
        ] {
            let (gate, function) = gated(verdict);
            let (inner, layer) = layer(Policy::new().on_connect_async(function));
            inner.answer("relay.test", &["203.0.113.77"]);
            let stream = layer
                .connect(peer("198.51.100.1:443"), WaitQueue::new())
                .unwrap();
            assert_eq!(stream.state(), StreamState::Connecting);
            assert!(inner.connected.lock().unwrap().is_empty());
            gate.open();
            assert_eq!(ends(Ok(stream)), ends_with);
            assert_eq!(inner.connected.lock().unwrap().pop(), reaches.map(peer));
        }
    }

    #[test]
    fn a_connection_given_up_while_a_function_decides_is_never_made() {
        let verdicts = [ConnectVerdict::Pass, ConnectVerdict::to("relay.test", 3128)];
        for (verdict, closes) in verdicts
            .into_iter()
            .flat_map(|v| [(v.clone(), false), (v, true)])
        {
            let (gate, function) = gated(verdict);
            let (inner, layer) = layer(Policy::new().on_connect_async(function));
            let stream = layer
                .connect(peer("198.51.100.1:443"), WaitQueue::new())
                .unwrap();
            if closes {
                // A socket that closes drops its stream, and tells it nothing.
                drop(stream);
            } else {
                stream.shutdown(wlk_vnet::Shutdown::Both).unwrap();
                assert_eq!(stream.state(), StreamState::Closed);
            }
            gate.open();
            // The next connection is decided after this one, by the same function.
            let next = layer.connect(peer("198.51.100.2:443"), WaitQueue::new());
            gate.open();
            // The stand-in has no address for the name, so it is asked for it once.
            let _ = ends(next);
            let reached = inner.connected.lock().unwrap().clone();
            assert!(!reached.contains(&peer("198.51.100.1:443")), "{closes}");
            assert!(inner.asked.lock().unwrap().len() <= 1, "{closes}");
        }
    }

    #[test]
    fn a_question_waits_for_a_function_that_answers_later() {
        let (gate, function) = gated(ResolveVerdict::Pass);
        let (inner, layer) = layer(
            Policy::new()
                .allow(["192.0.2.1"])
                .on_resolve_async(function),
        );
        inner.answer("later.test", &["203.0.113.1"]);
        let (send, answer) = std::sync::mpsc::channel();
        layer.lookup(
            Lookup::Name("later.test".into()),
            Box::new(move |found| send.send(found).unwrap()),
        );
        assert!(answer.try_recv().is_err());
        assert!(inner.asked.lock().unwrap().is_empty());
        gate.open();
        assert!(answer.recv_timeout(SOON).unwrap().is_ok());
        assert_eq!(tcp(&layer, "203.0.113.1:443"), REACHED);
    }

    /// A function that never answers.
    pub(super) fn never<Q>(_: Q) -> std::future::Pending<bool> {
        std::future::pending()
    }

    #[test]
    fn a_function_that_fails_refuses() {
        let brief = Duration::from_millis(20);
        let policies = [
            Policy::new()
                .on_resolve(|_| -> bool { panic!("resolve") })
                .on_connect(|_| -> bool { panic!("connect") }),
            Policy::new()
                .on_resolve_async(|_| async { panic!("resolve") as bool })
                .on_connect_async(|_| async { panic!("connect") as bool }),
            Policy::new()
                .on_resolve_async(|_| -> BoxFuture<'static, bool> { panic!("resolve") })
                .on_connect_async(|_| -> BoxFuture<'static, bool> { panic!("connect") }),
            // One that takes longer than the policy lets it.
            Policy::new()
                .on_resolve_async(never)
                .on_connect_async(never)
                .timeout(brief),
        ];
        for policy in policies {
            let (inner, layer) = layer(policy);
            inner.answer("any.test", &["203.0.113.1"]);
            assert_eq!(name(&layer, "any.test"), Err(LookupError::Refused));
            assert_eq!(tcp(&layer, "203.0.113.1:443"), REFUSED);
            let udp = layer.datagram(Domain::Inet, WaitQueue::new()).unwrap();
            let to = peer("203.0.113.1:53");
            // A flow whose function answers later learns of it at its next datagram.
            let _ = udp.send_to(b"q", to);
            eventually("the flow was refused", || {
                udp.send_to(b"q", to) == Err(REFUSED)
            });
            assert!(inner.sent.lock().unwrap().is_empty());
            assert!(inner.asked.lock().unwrap().is_empty());
            assert!(inner.connected.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn a_sandbox_that_closes_refuses_what_waits_for_a_function() {
        let (inner, layer, stop) = stoppable(
            Policy::new()
                .on_resolve_async(never)
                .on_connect_async(never),
        );
        let stream = layer.connect(peer("203.0.113.1:443"), WaitQueue::new());
        let (send, answer) = std::sync::mpsc::channel();
        layer.lookup(
            Lookup::Name("any.test".into()),
            Box::new(move |found| send.send(found).unwrap()),
        );
        assert!(answer.try_recv().is_err());
        stop.stop();
        assert_eq!(ends(stream), REFUSED);
        assert_eq!(
            answer.recv_timeout(SOON).unwrap(),
            Err(LookupError::Refused)
        );
        // And what is asked after it closed.
        assert_eq!(tcp(&layer, "203.0.113.1:443"), REFUSED);
        assert!(inner.connected.lock().unwrap().is_empty());

        // A closed sandbox's functions are not called, though they would pass everything.
        let calls = Arc::new(AtomicUsize::new(0));
        let (resolved, connected) = (calls.clone(), calls.clone());
        let (inner, layer, stop) = stoppable(
            Policy::new()
                .on_resolve_async(move |_| {
                    resolved.fetch_add(1, Ordering::Relaxed);
                    async { true }
                })
                .on_connect_async(move |_| {
                    connected.fetch_add(1, Ordering::Relaxed);
                    async { true }
                }),
        );
        inner.answer("any.test", &["203.0.113.1"]);
        stop.stop();
        assert_eq!(tcp(&layer, "203.0.113.1:443"), REFUSED);
        assert_eq!(name(&layer, "any.test"), Err(LookupError::Refused));
        assert_eq!(calls.load(Ordering::Relaxed), 0);
        assert!(inner.connected.lock().unwrap().is_empty());
        assert!(inner.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn a_layer_awaits_only_so_many_words() {
        let (inner, layer, stop) = stoppable(
            Policy::new()
                .on_resolve_async(never)
                .on_connect_async(never),
        );
        let waits = &layer.decisions.waits;
        // All but one of its places are taken.
        let taken = waits
            .clone()
            .try_acquire_many_owned(WAITS as u32 - 1)
            .unwrap();
        let last = layer.connect(peer("203.0.113.1:443"), WaitQueue::new());
        assert_eq!(last.as_ref().unwrap().state(), StreamState::Connecting);

        // What is asked past that fails as a network out of room does, and is not a
        // refusal: nothing was decided.
        assert_eq!(tcp(&layer, "203.0.113.2:443"), Errno::ENOBUFS);
        assert_eq!(name(&layer, "any.test"), Err(LookupError::Failed));
        let udp = layer.datagram(Domain::Inet, WaitQueue::new()).unwrap();
        let to = peer("203.0.113.3:53");
        assert_eq!(udp.send_to(b"q", to), Err(Errno::ENOBUFS));
        assert_eq!(udp.connect(Some(to)), Err(Errno::ENOBUFS));
        assert_eq!(waits.available_permits(), 0);

        // A wait that ends gives its place back, and the flow that found none asks anew.
        stop.stop();
        assert_eq!(ends(last), REFUSED);
        eventually("the place was given back", || {
            waits.available_permits() == 1
        });
        assert_eq!(udp.send_to(b"q", to), Ok(1));
        assert!(inner.sent.lock().unwrap().is_empty());
        drop(taken);
    }

    #[test]
    fn a_udp_flow_is_asked_about_once() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        let (inner, layer) = layer(Policy::new().on_connect(move |connection| {
            counted.fetch_add(1, Ordering::Relaxed);
            connection.port == 53
        }));
        let udp = layer.datagram(Domain::Inet, WaitQueue::new()).unwrap();
        for _ in 0..3 {
            assert_eq!(udp.send_to(b"q", peer("203.0.113.1:53")), Ok(1));
            assert_eq!(udp.send_to(b"q", peer("203.0.113.1:123")), Err(REFUSED));
        }
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        assert_eq!(udp.send_to(b"q", peer("203.0.113.2:53")), Ok(1));
        assert_eq!(udp.connect(Some(peer("203.0.113.2:53"))), Ok(()));
        assert_eq!(udp.connect(Some(peer("203.0.113.1:123"))), Err(REFUSED));
        assert_eq!(calls.load(Ordering::Relaxed), 3);
        // Another socket's flows are its own.
        let other = layer.datagram(Domain::Inet, WaitQueue::new()).unwrap();
        assert_eq!(other.send_to(b"q", peer("203.0.113.1:53")), Ok(1));
        assert_eq!(calls.load(Ordering::Relaxed), 4);
        assert_eq!(inner.sent.lock().unwrap().len(), 5);
        assert_eq!(
            *inner.joined.lock().unwrap(),
            [Some(peer("203.0.113.2:53"))]
        );

        // A socket remembers so many flows, and asks again about what it forgot.
        for port in 0..u16::try_from(FLOWS).unwrap() {
            let to = SocketAddr::new("203.0.113.3".parse().unwrap(), 1024 + port);
            assert_eq!(other.send_to(b"q", to), Err(REFUSED));
        }
        let before = calls.load(Ordering::Relaxed);
        assert_eq!(other.send_to(b"q", peer("203.0.113.1:53")), Ok(1));
        assert_eq!(calls.load(Ordering::Relaxed), before + 1);
    }

    #[test]
    fn a_udp_flow_holds_its_datagrams_while_a_function_decides() {
        let (gate, function) = gated(ConnectVerdict::Pass);
        let (inner, layer) = layer(Policy::new().on_connect_async(function));
        let udp = layer.datagram(Domain::Inet, WaitQueue::new()).unwrap();
        let to = peer("203.0.113.1:53");
        for _ in 0..HELD_DATAGRAMS + 4 {
            assert_eq!(udp.send_to(b"held", to), Ok(4));
        }
        assert!(inner.sent.lock().unwrap().is_empty());
        gate.open();
        eventually("the held datagrams were sent", || {
            inner.sent.lock().unwrap().len() == HELD_DATAGRAMS
        });
        // What follows goes at once, and the function is not asked again.
        assert_eq!(udp.send_to(b"next", to), Ok(4));
        assert_eq!(inner.sent.lock().unwrap().len(), HELD_DATAGRAMS + 1);
        assert!(inner.sent.lock().unwrap().iter().all(|sent| *sent == to));
    }

    #[test]
    fn a_udp_socket_holds_only_so_many_bytes() {
        let (gate, function) = gated(ConnectVerdict::Pass);
        let (inner, layer) = layer(Policy::new().on_connect_async(function));
        let udp = layer.datagram(Domain::Inet, WaitQueue::new()).unwrap();
        let large = vec![0; 60_000];
        let fit = HELD_BYTES / large.len();
        let (first, second) = (peer("203.0.113.1:53"), peer("203.0.113.2:53"));
        // The guest is told each was sent, as it is for a datagram a network drops.
        for _ in 0..fit + 3 {
            assert_eq!(udp.send_to(&large, first), Ok(large.len()));
        }
        // The room is the socket's, so another flow's datagrams find none.
        assert_eq!(udp.send_to(&large, second), Ok(large.len()));
        gate.open();
        gate.open();
        eventually("the held datagrams were sent", || {
            inner.sent.lock().unwrap().len() == fit
        });
        assert!(inner.sent.lock().unwrap().iter().all(|to| *to == first));

        // What was sent gave its room back.
        let third = peer("203.0.113.3:53");
        for _ in 0..fit {
            assert_eq!(udp.send_to(&large, third), Ok(large.len()));
        }
        gate.open();
        eventually("the next flow's datagrams were sent", || {
            inner.sent.lock().unwrap().len() == 2 * fit
        });
    }

    #[test]
    fn a_flow_asked_about_twice_at_once_is_asked_about_once() {
        let (inner, layer) = layer(Policy::new().on_connect(|_| true));
        let endpoint = inner.datagram(Domain::Inet, WaitQueue::new()).unwrap();
        let flows = Flows {
            inner: endpoint,
            backend: layer.inner.clone(),
            table: Mutex::default(),
            watched: AtomicBool::new(false),
        };
        let to = peer("203.0.113.1:53");
        // Two calls that both found the flow unknown: the first is to get the word.
        assert!(flows.ask(to, Some(b"first"), false).is_ok());
        assert!(matches!(
            flows.ask(to, Some(b"second"), false),
            Err(Sending::Held)
        ));
        // Neither call's datagram is lost.
        flows.settle(to, Some(to));
        assert_eq!(*inner.sent.lock().unwrap(), [to, to]);
        // One that comes after the word is told it.
        assert!(matches!(
            flows.ask(to, Some(b"third"), false),
            Err(Sending::To(target)) if target == to
        ));
    }

    #[test]
    fn a_flow_sent_on_elsewhere_is_remembered_the_longest() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        let (inner, layer) = layer(Policy::new().on_connect(move |connection| {
            counted.fetch_add(1, Ordering::Relaxed);
            match connection.port {
                53 => ConnectVerdict::to("203.0.113.77", 5353),
                _ => ConnectVerdict::Refuse,
            }
        }));
        let udp = layer.datagram(Domain::Inet, WaitQueue::new()).unwrap();
        let to = peer("198.51.100.1:53");
        assert_eq!(udp.send_to(b"q", to), Ok(1));
        // More flows than the socket remembers.
        for port in 0..u16::try_from(FLOWS).unwrap() + 8 {
            let other = SocketAddr::new("203.0.113.3".parse().unwrap(), 1024 + port);
            assert_eq!(udp.send_to(b"q", other), Err(REFUSED));
        }
        let before = calls.load(Ordering::Relaxed);
        assert_eq!(udp.send_to(b"q", to), Ok(1));
        assert_eq!(calls.load(Ordering::Relaxed), before);
        // What arrives from where it was sent on is still told by where the guest sent.
        inner.arrive("203.0.113.77:5353");
        assert_eq!(udp.recv_from(&mut [], false), Ok((0, 0, to)));
    }

    #[test]
    fn a_udp_socket_connected_to_a_flow_hears_nothing_until_it_is_decided() {
        for verdict in [ConnectVerdict::Pass, ConnectVerdict::Refuse] {
            let passes = verdict == ConnectVerdict::Pass;
            let (gate, function) = gated(verdict);
            let (inner, layer) = layer(
                Policy::new()
                    .allow(["192.0.2.1"])
                    .on_connect_async(function),
            );
            let udp = layer.datagram(Domain::Inet, WaitQueue::new()).unwrap();
            let (listed, to) = (peer("192.0.2.1:53"), peer("198.51.100.1:53"));
            // The socket spoke to another peer before, which may still answer.
            assert_eq!(udp.send_to(b"q", listed), Ok(1));
            assert_eq!(udp.connect(Some(to)), Ok(()));
            // The inner endpoint is not connected yet, and would let these through. A
            // connected socket hears from its peer alone, which was sent nothing so far.
            inner.arrive("192.0.2.1:53");
            inner.arrive("192.0.2.1:53");
            assert_eq!(udp.recv_from(&mut [], true), Err(Errno::EAGAIN));
            inner.arrive("192.0.2.1:53");
            assert_eq!(udp.recv_from(&mut [], false), Err(Errno::EAGAIN));
            assert!(inner.arrives.lock().unwrap().is_empty());

            gate.open();
            if passes {
                eventually("the socket was connected", || {
                    *inner.joined.lock().unwrap() == [Some(to)]
                });
                // From here the inner endpoint keeps out what is not its peer's.
                inner.arrive("198.51.100.1:53");
                assert_eq!(udp.recv_from(&mut [], false), Ok((0, 0, to)));
            } else {
                eventually("the flow was refused", || {
                    udp.send_to(b"q", to) == Err(REFUSED)
                });
                // Connected to a peer it may not reach, it still hears nothing.
                inner.arrive("192.0.2.1:53");
                assert_eq!(udp.recv_from(&mut [], false), Err(Errno::EAGAIN));
                assert!(inner.joined.lock().unwrap().is_empty());
                // Until it connects to nothing, or to something else.
                assert_eq!(udp.connect(None), Ok(()));
                inner.arrive("192.0.2.1:53");
                assert_eq!(udp.recv_from(&mut [], false), Ok((0, 0, listed)));
            }
        }
    }

    #[test]
    fn a_udp_socket_connected_while_a_function_decides_is_connected_after() {
        let (gate, function) = gated(ConnectVerdict::to("relay.test", 5353));
        let (inner, layer) = layer(Policy::new().on_connect_async(function));
        inner.answer("relay.test", &["203.0.113.77"]);
        let udp = layer.datagram(Domain::Inet, WaitQueue::new()).unwrap();
        let (to, relay) = (peer("198.51.100.1:53"), peer("203.0.113.77:5353"));
        assert_eq!(udp.connect(Some(to)), Ok(()));
        assert_eq!(udp.send_to(b"q", to), Ok(1));
        assert!(inner.joined.lock().unwrap().is_empty());
        gate.open();
        eventually("the held datagram was sent", || {
            !inner.sent.lock().unwrap().is_empty()
        });
        assert_eq!(*inner.joined.lock().unwrap(), [Some(relay)]);
        assert_eq!(*inner.sent.lock().unwrap(), [relay]);
        // The guest sent to one address, and that is where its answers come from, in
        // whichever form the inner endpoint tells the sender.
        inner.arrive("203.0.113.77:5353");
        assert_eq!(udp.recv_from(&mut [], false), Ok((0, 0, to)));
        inner.arrive("[::ffff:203.0.113.77]:5353");
        assert_eq!(udp.recv_from(&mut [], false), Ok((0, 0, to)));
        inner.arrive("203.0.113.5:5353");
        assert_eq!(
            udp.recv_from(&mut [], false),
            Ok((0, 0, peer("203.0.113.5:5353")))
        );
        assert_eq!(udp.connect(None), Ok(()));
        assert_eq!(inner.joined.lock().unwrap().last(), Some(&None));
    }

    #[test]
    fn a_udp_socket_that_connects_elsewhere_is_not_connected_to_what_it_left() {
        let (gate, function) = gated(ConnectVerdict::Pass);
        let (inner, layer) = layer(
            Policy::new()
                .allow(["192.0.2.1"])
                .on_connect_async(function),
        );
        let udp = layer.datagram(Domain::Inet, WaitQueue::new()).unwrap();
        let (undecided, listed) = (peer("198.51.100.1:53"), peer("192.0.2.1:53"));
        assert_eq!(udp.connect(Some(undecided)), Ok(()));
        assert_eq!(udp.send_to(b"q", undecided), Ok(1));
        // The lists decide this one at once, while the function still has the other.
        assert_eq!(udp.connect(Some(listed)), Ok(()));
        gate.open();
        eventually("the held datagram was sent", || {
            !inner.sent.lock().unwrap().is_empty()
        });
        assert_eq!(*inner.joined.lock().unwrap(), [Some(listed)]);
        assert_eq!(*inner.sent.lock().unwrap(), [undecided]);
    }

    #[test]
    fn a_udp_flow_sent_to_a_name_without_an_address_asks_again() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        let (inner, layer) = layer(Policy::new().on_connect(move |_| {
            counted.fetch_add(1, Ordering::Relaxed);
            ConnectVerdict::host("relay.test")
        }));
        let udp = layer.datagram(Domain::Inet, WaitQueue::new()).unwrap();
        let to = peer("198.51.100.1:53");
        assert_eq!(udp.send_to(b"q", to), Ok(1));
        assert!(inner.sent.lock().unwrap().is_empty());
        inner.answer("relay.test", &["203.0.113.77"]);
        assert_eq!(udp.send_to(b"q", to), Ok(1));
        assert_eq!(udp.send_to(b"q", to), Ok(1));
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        assert_eq!(
            *inner.sent.lock().unwrap(),
            [peer("203.0.113.77:53"), peer("203.0.113.77:53")]
        );
    }
}
