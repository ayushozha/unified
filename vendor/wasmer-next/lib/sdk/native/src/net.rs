//! A sandbox's network as a description: an exit wrapped by layers.
//!
//! ```no_run
//! use wasmer_sdk::net::{Network, Policy};
//!
//! let network = Network::host().policy(
//!     Policy::new()
//!         .allow(["registry.npmjs.org:443", "*.githubusercontent.com"])
//!         .deny(["private"]),
//! );
//! ```
//!
//! Each method wraps the network it is called on, so the last one sees the guest first.
//! The description holds no sockets: a sandbox builds its network from it when it is
//! created, and one description can be given to several sandboxes.
//!
//! The exits are [`Network::host`], [`Network::offline`] and [`Network::provider`]. The
//! layers are [`Network::policy`], with lists of patterns and functions for what the lists
//! leave open, and [`Network::route`] and [`Network::route_fn`], which answer HTTP for a
//! host name:
//!
//! ```no_run
//! use wasmer_sdk::net::{Body, Network, Response};
//!
//! let network = Network::host()
//!     .route("deb.debian.org", "https://debian-mirror.example")
//!     .route_fn("api.local", |request| async move {
//!         Ok(Response::new(Body::from(format!("you asked for {}", request.uri().path()))))
//!     });
//! ```

// The layers are built where a sandbox can have a backend for them to wrap: on a native
// client on Unix, and on a client that runs on its embedder's runtime.
#![cfg_attr(
    not(all(feature = "wasix", any(unix, not(feature = "sys")))),
    allow(dead_code)
)]

mod functions;
mod routes;
mod stream;

pub(crate) use functions::Ask;
pub use functions::{
    ConnectVerdict, Connection, NameSource, Question, ResolveVerdict, Sniff, Transport,
};
#[cfg(all(feature = "wasix", any(unix, not(feature = "sys"))))]
pub(crate) use routes::Answer;
#[cfg(feature = "wasix")]
pub(crate) use routes::RouteTable;
pub(crate) use routes::Routes;
pub use routes::{Body, BodyRoom, Request, Response, WholeRequest};
pub use stream::GuestStream;
#[cfg(feature = "wasix")]
pub(crate) use stream::io_error;

use crate::{Error, NetworkPolicy, Result, network_api::DynNetworkProvider};
use std::{
    collections::HashMap,
    future::Future,
    net::{IpAddr, Ipv6Addr},
    sync::Arc,
    time::Duration,
};

/// What a sandbox's programs can reach: an exit and the layers around it.
///
/// A sandbox has one network, made when the sandbox is created and shared by its commands:
/// a server one command starts is reachable from another at `localhost`, and a port one of
/// them holds is taken for the others.
#[derive(Clone, Debug)]
pub struct Network {
    pub(crate) exit: Exit,
    /// Innermost first.
    pub(crate) layers: Vec<Layer>,
}

/// What wraps a network.
#[derive(Clone, Debug)]
pub(crate) enum Layer {
    Policy(Policy),
    Routes(Routes),
}

/// Where a network's traffic leaves.
#[derive(Clone, Debug)]
pub(crate) enum Exit {
    /// No sockets at all ([`NetworkPolicy::Disabled`]).
    Disabled,
    /// The kernel's own host network ([`NetworkPolicy::Native`], [`NetworkPolicy::Host`]).
    Host,
    /// Nowhere: loopback only.
    Offline,
    Provider(DynNetworkProvider),
    /// A namespace the embedder made, such as one on a virtual switch.
    Namespace(Namespace),
}

#[derive(Clone)]
pub(crate) struct Namespace(pub(crate) Arc<wlk_vnet::Net>);

impl std::fmt::Debug for Namespace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Namespace")
    }
}

impl Network {
    /// The host's sockets and resolver, through the kernel's own host network
    /// ([`NetworkPolicy::Native`]). Guest listeners stay private unless published
    /// ([`crate::SandboxBuilder::publish`], [`crate::SandboxBuilder::auto_publish`]). On
    /// native clients on Unix.
    #[must_use]
    pub fn host() -> Self {
        Self::exit(Exit::Host)
    }

    /// No exit: the sandbox's programs have loopback, shared between its commands, and
    /// nothing leaves the sandbox.
    #[must_use]
    pub fn offline() -> Self {
        Self::exit(Exit::Offline)
    }

    /// Traffic leaves through `provider`, which is asked for every bind and connection of
    /// the sandbox's programs, loopback included, so it decides what `localhost` reaches.
    /// The sandbox's commands share one port space on top of that.
    #[must_use]
    pub fn provider(provider: DynNetworkProvider) -> Self {
        Self::exit(Exit::Provider(provider))
    }

    /// An existing namespace, such as one of a virtual switch, with the routes, peers and
    /// admission policy it was made with. It takes no layers, sandbox rules or published
    /// ports: those belong to whoever made the namespace.
    #[must_use]
    pub fn namespace(net: Arc<wlk_vnet::Net>) -> Self {
        Self::exit(Exit::Namespace(Namespace(net)))
    }

    fn exit(exit: Exit) -> Self {
        Self {
            exit,
            layers: Vec::new(),
        }
    }

    /// Wraps this network in `policy`, which decides each DNS question and each outbound
    /// connection or datagram before this network sees it.
    #[must_use]
    pub fn policy(mut self, policy: Policy) -> Self {
        self.layers.push(Layer::Policy(policy));
        self
    }

    /// Wraps this network in a route that answers `http://host` by sending each request
    /// on to `url`: `http://host/path?q` becomes `url/path?q`, with the request's method,
    /// headers and body.
    ///
    /// `host` is a name, or `*.name` for the names under it, then `:port` when the route
    /// is not for port 80. The name resolves, for this sandbox only, to an address the
    /// route answers at; on a port without a route, a connection to it goes on to this
    /// network under the real name, so `https://host` still reaches the real host. A
    /// policy around the route decides that connection by the name's real address.
    ///
    /// The request is sent from the host by the client's HTTP client, not through this
    /// network: no policy under the route sees `url`, so a route reaches what the
    /// sandbox's programs otherwise cannot. Redirects are followed there too. A request
    /// whose path would leave `url`'s (`/../x`) is answered `400` and not sent.
    ///
    /// `route` and `route_fn` calls that follow each other make one layer, where the
    /// route that spells out the most of a name answers it.
    #[must_use]
    pub fn route(self, host: impl Into<String>, url: impl Into<String>) -> Self {
        self.routed(host.into(), routes::Target::Forward(url.into()))
    }

    /// Wraps this network in a route that answers `http://host` with `handler`, called
    /// with each request and awaited for its response. `host` is as for
    /// [`Network::route`].
    ///
    /// Bodies are streams in both directions. The future is dropped when the guest closes
    /// its connection or the sandbox closes. An error answers the guest with `500`. What
    /// the handler itself fetches leaves from the host: it is the embedder's code.
    #[must_use]
    pub fn route_fn<F, R>(self, host: impl Into<String>, handler: F) -> Self
    where
        F: Fn(Request) -> R + Send + Sync + 'static,
        R: Future<Output = Result<Response>> + Send + 'static,
    {
        let handler: routes::Handler = Arc::new(move |request| Box::pin(handler(request)));
        self.routed(host.into(), routes::Target::Handler(handler))
    }

    fn routed(mut self, host: String, target: routes::Target) -> Self {
        if !matches!(self.layers.last(), Some(Layer::Routes(_))) {
            self.layers.push(Layer::Routes(Routes::default()));
        }
        if let Some(Layer::Routes(routes)) = self.layers.last_mut() {
            routes.push(host, target);
        }
        self
    }
}

impl From<NetworkPolicy> for Network {
    fn from(policy: NetworkPolicy) -> Self {
        Self::exit(match policy {
            NetworkPolicy::Disabled => Exit::Disabled,
            NetworkPolicy::Host | NetworkPolicy::Native => Exit::Host,
        })
    }
}

/// Lists of patterns that admit or refuse names and addresses, and functions that decide
/// what the lists leave open.
///
/// A pattern is `[transport "://"] target [":" ports]`: the transport is `tcp` or `udp`
/// (both when left out), the target a name, `*.name`, `*`, an IP address, a CIDR block,
/// `[ipv6]`, or one of the sets `private`, `loopback` and `link-local`, and the ports one
/// port or `first-last` (all when left out).
///
/// `private` is 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16 and fc00::/7 only. It does not
/// cover the host's loopback, which a guest reaches at the gateway address 10.0.2.2,
/// link-local addresses (`169.254.169.254`, the cloud metadata address) or 100.64.0.0/10:
/// deny `private`, `loopback` and `link-local` together to keep a guest off all but the last.
///
/// `deny` is checked first. With an `allow` list, what it does not match is refused; with
/// none, what `deny` does not match goes through. A name pattern admits the DNS question
/// for the name and connections to the addresses it was answered with. An address pattern
/// admits connections to those addresses however the guest learned them.
///
/// A function is asked about what no list decided: [`Policy::on_resolve`] about a DNS
/// question, [`Policy::on_connect`] about a TCP connection or a UDP flow. What `deny`
/// matches is refused and what `allow` matches goes through without a call, so a function
/// cannot undo a list. Where there is no function for it, what the lists leave open is
/// refused when there is an `allow` list and goes through when there is none. Without an
/// `on_connect` function, a name that the `on_resolve` function admitted counts as allowed
/// for the connections to its addresses.
///
/// ```no_run
/// use wasmer_sdk::net::{ConnectVerdict, Network, Policy};
///
/// let network = Network::host().policy(
///     Policy::new()
///         .allow(["registry.npmjs.org:443"])
///         .on_resolve(|question| question.name.ends_with(".example.org"))
///         .on_connect(|connection| match connection.port {
///             25 => ConnectVerdict::to("smtp.example.org", 2525),
///             port => (port == 443).into(),
///         }),
/// );
/// ```
#[derive(Clone, Debug, Default)]
pub struct Policy {
    allow: Option<Vec<String>>,
    deny: Vec<String>,
    resolve: Option<Ask<Question, ResolveVerdict>>,
    connect: Option<Ask<Connection, ConnectVerdict>>,
    timeout: Option<Duration>,
    sniff: Option<Vec<(u16, Sniff)>>,
}

/// How long an `_async` function of a policy may take, unless [`Policy::timeout`] says.
const FUNCTION_TIMEOUT: Duration = Duration::from_secs(10);

/// The ports a policy sniffs, unless [`Policy::sniff`] says.
const SNIFFED_PORTS: [(u16, Sniff); 2] = [(443, Sniff::Tls), (80, Sniff::Http)];

/// How long a held connection waits for the guest to name its host. A guest that speaks
/// second, as on a port that carries another protocol, is decided without a name then.
/// It is also how long what a guest wrote is still sent on once it closed its socket.
const SNIFF_WAIT: Duration = Duration::from_secs(5);

impl Policy {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds to the `allow` list. Once called, even with no pattern, everything the list
    /// does not match is refused.
    #[must_use]
    pub fn allow<S: Into<String>>(mut self, patterns: impl IntoIterator<Item = S>) -> Self {
        self.allow
            .get_or_insert_default()
            .extend(patterns.into_iter().map(Into::into));
        self
    }

    /// Adds to the `deny` list.
    #[must_use]
    pub fn deny<S: Into<String>>(mut self, patterns: impl IntoIterator<Item = S>) -> Self {
        self.deny.extend(patterns.into_iter().map(Into::into));
        self
    }

    /// Asks `function` about each DNS question the lists do not decide. It returns a
    /// [`ResolveVerdict`], or a `bool`: whether the network under the policy resolves the
    /// name.
    ///
    /// The function runs inline, on the thread that asks, so it must not wait. A panic
    /// refuses. A later call of this method or of [`Policy::on_resolve_async`] replaces
    /// the function.
    #[must_use]
    pub fn on_resolve<F, V>(mut self, function: F) -> Self
    where
        F: Fn(&Question) -> V + Send + Sync + 'static,
        V: Into<ResolveVerdict>,
    {
        self.resolve = Some(Ask::Now(Arc::new(move |question| {
            function(question).into()
        })));
        self
    }

    /// [`Policy::on_resolve`] with a function that has to wait: its future is awaited on
    /// the client's runtime, and the guest's question waits for it. A future that takes
    /// longer than [`Policy::timeout`] refuses, as does a panic. The future is dropped
    /// when the sandbox closes.
    ///
    /// A policy awaits 4096 of its functions' futures at a time. A question past that is
    /// answered `SERVFAIL`, and a connection or datagram fails with `ENOBUFS`.
    #[must_use]
    pub fn on_resolve_async<F, R, V>(mut self, function: F) -> Self
    where
        F: Fn(Question) -> R + Send + Sync + 'static,
        R: Future<Output = V> + Send + 'static,
        V: Into<ResolveVerdict>,
    {
        self.resolve = Some(Ask::Later(Arc::new(move |question| {
            let asked = function(question);
            Box::pin(async move { asked.await.into() })
        })));
        self
    }

    /// Asks `function` about each TCP connection and each UDP flow the lists do not
    /// decide: once when the guest connects, and for UDP once for each address and port a
    /// socket sends to. It returns a [`ConnectVerdict`], or a `bool`: whether the network
    /// under the policy makes the connection.
    ///
    /// The function runs inline, on the thread that asks, so it must not wait. A panic
    /// refuses. A later call of this method or of [`Policy::on_connect_async`] replaces
    /// the function.
    ///
    /// A TCP connection to port 443 or 80 is asked about with the host name the guest
    /// writes first, and is open for the guest until then: see [`Policy::sniff`].
    #[must_use]
    pub fn on_connect<F, V>(mut self, function: F) -> Self
    where
        F: Fn(&Connection) -> V + Send + Sync + 'static,
        V: Into<ConnectVerdict>,
    {
        self.connect = Some(Ask::Now(Arc::new(move |connection| {
            function(connection).into()
        })));
        self
    }

    /// [`Policy::on_connect`] with a function that has to wait: its future is awaited on
    /// the client's runtime. A TCP connection stays in progress meanwhile, so a refusal is
    /// the guest's `connect` failing with `EPERM`, and not a reset, unless its port is
    /// sniffed ([`Policy::sniff`]). The datagrams of a UDP
    /// flow are held meanwhile, up to sixteen of them and 256 KiB for all the flows of
    /// its socket, then sent or dropped; the guest's calls that sent them have returned
    /// by then, so it learns of a refusal from the next one, which fails with `EPERM`.
    ///
    /// A future that takes longer than [`Policy::timeout`] refuses, as does a panic. The
    /// future is dropped when the sandbox closes.
    #[must_use]
    pub fn on_connect_async<F, R, V>(mut self, function: F) -> Self
    where
        F: Fn(Connection) -> R + Send + Sync + 'static,
        R: Future<Output = V> + Send + 'static,
        V: Into<ConnectVerdict>,
    {
        self.connect = Some(Ask::Later(Arc::new(move |connection| {
            let asked = function(connection);
            Box::pin(async move { asked.await.into() })
        })));
        self
    }

    /// How long an `_async` function may take before its question or connection is
    /// refused: 10 seconds unless set. A function that runs inline has no limit.
    #[must_use]
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// The ports whose TCP connections tell [`Policy::on_connect`] the host name the
    /// guest wrote, and what the guest's first bytes are read as: `[(443, Sniff::Tls),
    /// (80, Sniff::Http)]` unless set. This replaces them, and without a port nothing is
    /// sniffed.
    ///
    /// A connection to a sniffed port that the lists leave open is open for the guest at
    /// once, and held: it is decided when the guest has named a host, sent something
    /// that names none, or sent nothing for five seconds. Then:
    ///
    /// - The lists have already decided, by the address, when the guest connected. The
    ///   name the guest wrote does not change what they say.
    /// - The function is told the written name, with [`Connection::name_source`]
    ///   [`NameSource::Tls`] or [`NameSource::Http`], only when this policy answered that
    ///   name with the address the guest connected to: it picks which of the address's
    ///   names the connection is for, as behind a CDN. Any other written name is not
    ///   told and not resolved, and the function is told the name the address was
    ///   answered for, if any.
    /// - The connection goes to [`Connection::address`], or where the function sends
    ///   it, as on any other port.
    /// - A refusal resets the connection, which was open by then, where it is `EPERM`
    ///   from `connect` on other ports.
    ///
    /// The function for a held connection runs on the client's runtime, a plain closure
    /// too. Only TCP is sniffed, and only a connection's first bytes: the requests that
    /// follow on it are not read. An HTTP request names its host when it has one `Host`
    /// and asks for a path: a request for a proxy, whose target is a URL, names none.
    /// A policy without a `connect` function sniffs nothing.
    #[must_use]
    pub fn sniff(mut self, ports: impl IntoIterator<Item = (u16, Sniff)>) -> Self {
        self.sniff = Some(ports.into_iter().collect());
        self
    }

    /// Checks that every pattern of the lists can be read, as creating a sandbox does:
    /// for code that takes patterns from its users and reports a bad one before then.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidArgument`], naming the list and the pattern.
    pub fn check(&self) -> Result<()> {
        self.compile().map(drop)
    }

    /// Parses the lists.
    pub(crate) fn compile(&self) -> Result<Rules> {
        let parse = |list: &[String], method| {
            list.iter()
                .map(|pattern| Pattern::parse(pattern, method))
                .collect::<Result<Vec<_>>>()
        };
        Ok(Rules {
            allow: self
                .allow
                .as_deref()
                .map(|list| parse(list, "Policy::allow"))
                .transpose()?,
            deny: parse(&self.deny, "Policy::deny")?,
            resolve: self.resolve.clone(),
            connect: self.connect.clone(),
            timeout: self.timeout.unwrap_or(FUNCTION_TIMEOUT),
            sniff: self
                .sniff
                .as_deref()
                .unwrap_or(&SNIFFED_PORTS)
                .iter()
                .copied()
                .collect(),
            sniff_wait: SNIFF_WAIT,
        })
    }
}

/// A policy's lists, parsed, and its functions.
#[derive(Clone, Debug)]
pub(crate) struct Rules {
    pub(crate) allow: Option<Vec<Pattern>>,
    pub(crate) deny: Vec<Pattern>,
    pub(crate) resolve: Option<Ask<Question, ResolveVerdict>>,
    pub(crate) connect: Option<Ask<Connection, ConnectVerdict>>,
    /// How long a function that answers later may take.
    pub(crate) timeout: Duration,
    /// The ports whose connections are held for the name the guest writes. When a port
    /// was given twice, the last one counts.
    pub(crate) sniff: HashMap<u16, Sniff>,
    /// How long a held connection waits for that name, and for its connection to be
    /// made once the guest closed its socket.
    pub(crate) sniff_wait: Duration,
}

/// The transports and ports a pattern covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Scope {
    tcp: bool,
    udp: bool,
    /// First and last port, inclusive.
    ports: (u16, u16),
}

impl Scope {
    /// Every transport and port.
    pub(crate) const EVERYTHING: Self = Self {
        tcp: true,
        udp: true,
        ports: (0, u16::MAX),
    };

    pub(crate) fn covers(self, transport: Transport, port: u16) -> bool {
        let transport = match transport {
            Transport::Tcp => self.tcp,
            Transport::Udp => self.udp,
        };
        transport && (self.ports.0..=self.ports.1).contains(&port)
    }

    pub(crate) fn is_everything(self) -> bool {
        self == Self::EVERYTHING
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    /// `*`: every name and every address.
    Any,
    /// A name, lower case, without the trailing dot.
    Name(String),
    /// `*.name`: every name under `name`, which itself is not included.
    Under(String),
    /// An address or a CIDR block: the network address and its prefix length.
    Block(IpAddr, u8),
    Private,
    Loopback,
    LinkLocal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pattern {
    target: Target,
    pub(crate) scope: Scope,
}

impl Pattern {
    fn parse(pattern: &str, method: &str) -> Result<Self> {
        let invalid = |why: &str| Error::InvalidArgument {
            message: format!("`{method}`: `{pattern}` is not a pattern: {why}"),
        };
        let (tcp, udp, rest) = match pattern.split_once("://") {
            Some(("tcp", rest)) => (true, false, rest),
            Some(("udp", rest)) => (false, true, rest),
            Some(_) => return Err(invalid("the transport is `tcp` or `udp`")),
            None => (true, true, pattern),
        };
        let (target, ports) = split_ports(rest).map_err(invalid)?;
        let target = parse_target(target).map_err(invalid)?;
        Ok(Self {
            target,
            scope: Scope { tcp, udp, ports },
        })
    }

    /// Whether the pattern names hosts, and so says something about the addresses their
    /// names are answered with.
    pub(crate) fn is_name(&self) -> bool {
        matches!(self.target, Target::Name(_) | Target::Under(_))
    }

    /// Whether the pattern is about `name` (lower case, no trailing dot).
    pub(crate) fn matches_name(&self, name: &str) -> bool {
        match &self.target {
            Target::Any => true,
            Target::Name(exact) => exact == name,
            Target::Under(parent) => name
                .strip_suffix(parent.as_str())
                .is_some_and(|head| head.ends_with('.') && head.len() > 1),
            _ => false,
        }
    }

    /// Whether the pattern is about the address `ip`, written as an address.
    pub(crate) fn matches_address(&self, ip: IpAddr) -> bool {
        let ip = ip.to_canonical();
        match (&self.target, ip) {
            (Target::Any, _) => true,
            (Target::Block(IpAddr::V4(net), prefix), IpAddr::V4(ip)) => {
                let mask = u32::MAX.checked_shl(32 - u32::from(*prefix)).unwrap_or(0);
                u32::from(ip) & mask == u32::from(*net) & mask
            }
            (Target::Block(IpAddr::V6(net), prefix), IpAddr::V6(ip)) => {
                let mask = u128::MAX.checked_shl(128 - u32::from(*prefix)).unwrap_or(0);
                u128::from(ip) & mask == u128::from(*net) & mask
            }
            (Target::Private, IpAddr::V4(ip)) => ip.is_private(),
            (Target::Private, IpAddr::V6(ip)) => ip.is_unique_local(),
            (Target::Loopback, ip) => ip.is_loopback(),
            (Target::LinkLocal, IpAddr::V4(ip)) => ip.is_link_local(),
            (Target::LinkLocal, IpAddr::V6(ip)) => ip.is_unicast_link_local(),
            _ => false,
        }
    }
}

/// Splits `target[:ports]`. A bare IPv6 address or block has no ports; `[ipv6]` may.
fn split_ports(rest: &str) -> std::result::Result<(&str, (u16, u16)), &'static str> {
    const ALL: (u16, u16) = (0, u16::MAX);
    if let Some(bracketed) = rest.strip_prefix('[') {
        let (address, after) = bracketed.split_once(']').ok_or("`[` without `]`")?;
        return match after.strip_prefix(':') {
            Some(ports) => Ok((address, parse_ports(ports)?)),
            None if after.is_empty() => Ok((address, ALL)),
            None => Err("after `]` comes `:` and the ports"),
        };
    }
    let block = rest.split_once('/').map_or(rest, |(address, _)| address);
    if block.parse::<Ipv6Addr>().is_ok() {
        return Ok((rest, ALL));
    }
    match rest.rsplit_once(':') {
        Some((target, ports)) => Ok((target, parse_ports(ports)?)),
        None => Ok((rest, ALL)),
    }
}

fn parse_ports(ports: &str) -> std::result::Result<(u16, u16), &'static str> {
    const WHY: &str = "the ports are one port or `first-last`";
    let (first, last) = ports.split_once('-').unwrap_or((ports, ports));
    let first = first.parse().map_err(|_| WHY)?;
    let last = last.parse().map_err(|_| WHY)?;
    if first > last {
        return Err(WHY);
    }
    Ok((first, last))
}

fn parse_target(target: &str) -> std::result::Result<Target, &'static str> {
    match target {
        "" => return Err("it names no target"),
        "*" => return Ok(Target::Any),
        "private" => return Ok(Target::Private),
        "loopback" => return Ok(Target::Loopback),
        "link-local" => return Ok(Target::LinkLocal),
        _ => {}
    }
    if let Ok(ip) = target.parse::<IpAddr>() {
        let prefix = if ip.is_ipv4() { 32 } else { 128 };
        return Ok(Target::Block(ip, prefix));
    }
    if let Some((address, prefix)) = target.split_once('/') {
        const WHY: &str = "a block is an address, `/` and a prefix length";
        let ip = address.parse::<IpAddr>().map_err(|_| WHY)?;
        let prefix = prefix.parse::<u8>().map_err(|_| WHY)?;
        let longest = if ip.is_ipv4() { 32 } else { 128 };
        if prefix > longest {
            return Err(WHY);
        }
        return Ok(Target::Block(ip, prefix));
    }
    let (under, name) = match target.strip_prefix("*.") {
        Some(name) => (true, name),
        None => (false, target),
    };
    let name = normalize_name(name).ok_or("a name is letters, digits, `-`, `_` and `.`")?;
    // A name that is all digits and dots is a mistyped address, not a host.
    if name.split('.').all(|label| label.parse::<u64>().is_ok()) {
        return Err("it is neither an address nor a name");
    }
    Ok(if under {
        Target::Under(name)
    } else {
        Target::Name(name)
    })
}

/// A DNS name as the lists compare it: lower case, without the trailing dot. `None` when it
/// is not a host name.
pub(crate) fn normalize_name(name: &str) -> Option<String> {
    let name = name.strip_suffix('.').unwrap_or(name);
    let label = |label: &str| {
        !label.is_empty()
            && label.len() <= 63
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    };
    (name.len() <= 253 && name.split('.').all(label)).then(|| name.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern(text: &str) -> Pattern {
        Pattern::parse(text, "Policy::allow").unwrap()
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn name_patterns_match_names_and_keep_their_scope() {
        let npm = pattern("Registry.NPMJS.org.:443");
        assert!(npm.matches_name("registry.npmjs.org"));
        assert!(!npm.matches_name("npmjs.org"));
        assert!(!npm.matches_address(ip("192.0.2.1")));
        assert!(npm.scope.covers(Transport::Tcp, 443));
        assert!(npm.scope.covers(Transport::Udp, 443));
        assert!(!npm.scope.covers(Transport::Tcp, 80));

        let under = pattern("*.b.com");
        assert!(under.matches_name("x.b.com"));
        assert!(under.matches_name("y.x.b.com"));
        assert!(!under.matches_name("b.com"));
        assert!(!under.matches_name("xb.com"));
        assert!(under.scope.is_everything());

        assert!(pattern("*").matches_name("anything.example"));
        assert!(pattern("*").matches_address(ip("2001:db8::1")));
    }

    #[test]
    fn address_patterns_match_addresses_blocks_and_sets() {
        let block = pattern("10.0.0.0/8:5432");
        assert!(block.matches_address(ip("10.200.3.4")));
        assert!(!block.matches_address(ip("11.0.0.1")));
        assert!(block.scope.covers(Transport::Tcp, 5432));
        assert!(!block.matches_name("10.200.3.4"));

        let dns = pattern("udp://1.1.1.1:53");
        assert!(dns.matches_address(ip("1.1.1.1")));
        // An IPv4-mapped address is the IPv4 address.
        assert!(dns.matches_address(ip("::ffff:1.1.1.1")));
        assert!(dns.scope.covers(Transport::Udp, 53));
        assert!(!dns.scope.covers(Transport::Tcp, 53));

        assert!(pattern("0.0.0.0/0").matches_address(ip("203.0.113.9")));
        assert!(pattern("2001:db8::/32").matches_address(ip("2001:db8:1::7")));
        assert!(pattern("2001:db8::1").scope.is_everything());
        let bracketed = pattern("tcp://[2001:db8::1]:8000-8100");
        assert!(bracketed.matches_address(ip("2001:db8::1")));
        assert!(bracketed.scope.covers(Transport::Tcp, 8050));
        assert!(!bracketed.scope.covers(Transport::Tcp, 8101));

        assert!(pattern("private").matches_address(ip("192.168.1.9")));
        assert!(pattern("private").matches_address(ip("fd00::1")));
        assert!(!pattern("private").matches_address(ip("8.8.8.8")));
        assert!(pattern("loopback").matches_address(ip("127.0.0.53")));
        assert!(pattern("loopback").matches_address(ip("::1")));
        assert!(pattern("link-local").matches_address(ip("169.254.169.254")));
        assert!(pattern("link-local").matches_address(ip("fe80::1")));
    }

    #[test]
    fn a_bad_pattern_names_the_method_and_the_pattern() {
        for bad in [
            "",
            "ftp://example.org",
            "example.org:http",
            "example.org:90-80",
            "10.0.0.0/33",
            "10.0.0",
            "exa mple.org",
            "[2001:db8::1",
        ] {
            let error = Policy::new().deny([bad]).compile().unwrap_err();
            let Error::InvalidArgument { message } = error else {
                panic!("{bad}: {error:?}");
            };
            assert!(message.starts_with("`Policy::deny`: "), "{message}");
            assert!(message.contains(&format!("`{bad}`")), "{message}");
        }
    }
}
