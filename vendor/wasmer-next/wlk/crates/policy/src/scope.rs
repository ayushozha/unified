//! Rules of engagement for guest networking: an approved scope of hosts and address
//! blocks, a time window and techniques, checked on every DNS question, connection, bind
//! and socket family. The embedder supplies the exact policy bytes and their SHA-256.
//!
//! Decisions, in order. Any failure refuses, and every refusal is recorded as a
//! [`Denial`]:
//!
//! 1. The policy bytes hash to the approved digest (checked once, when the policy is made:
//!    the verified bytes are kept immutably with the rules compiled from them, so a later
//!    rehash could never differ), and now is inside `notBefore..=notAfter`, checked on
//!    every call.
//! 2. Addresses are canonical first: an IPv4-mapped or IPv4-compatible IPv6 address, or one
//!    under the NAT64 well-known prefix, is judged as the IPv4 address it carries.
//! 3. Addresses no scope can grant are refused: unspecified, link-local, cloud metadata,
//!    multicast and broadcast, IPv6 transition prefixes (6to4, Teredo, local NAT64,
//!    site-local) and the embedder's host aliases (the gateway that reaches the host's
//!    loopback). Guest loopback is the guest's own namespace and is admitted.
//! 4. `denyCidrs`, then any `denyHosts` name the address was answered for, refuse.
//! 5. An address is in scope when `allowCidrs` covers it, or when a DNS answer for a name
//!    that `allowHosts` covers gave it to the guest in this session (pinning): a host rule
//!    never admits an address the guest learned elsewhere.
//! 6. TCP is admitted. UDP needs the `udp` technique (the namespace's own DNS server is
//!    admitted by the network itself). Binding or listening on a non-loopback address
//!    needs `listen`; `AF_NETLINK` needs `netlink`; `AF_PACKET` needs `packet-capture`.
//!    Raw IP and ICMP stay refused whatever the techniques: their addresses are not checked.
//! 7. The guest resolves names only through the namespace's DNS server, judged per name
//!    (SEC-20a). Without the `direct-dns` technique every other DNS, DNS over TLS or QUIC,
//!    mDNS and LLMNR port is refused. Well-known public resolvers are refused as
//!    destinations, and their DNS over HTTPS names as questions, unless a rule names them
//!    exactly: a single-address `allowCidrs` entry, or an `allowHosts` entry for that very
//!    name. A DNS answer for an allowed name is pinned only when it is a public address or
//!    `allowCidrs` covers it: a private, loopback or hard-blocked answer is a rebinding
//!    attempt, refused and recorded.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    fmt::{self, Write as _},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};
use wlk_vnet::{NetworkPolicy, PolicyDirection, PolicyTransport};

/// Largest policy document accepted, in bytes.
pub const MAX_POLICY_BYTES: usize = 1 << 20;
/// Denials kept for [`ScopePolicy::drain_denials`] before the oldest are dropped.
pub const MAX_QUEUED_DENIALS: usize = 4096;
/// Distinct pinned addresses per session. Past this, answers are not pinned (and so not
/// admitted by host rules) and a denial records it.
pub const MAX_PINNED_ADDRESSES: usize = 65_536;

/// Techniques that change what the network admits. Others are kept for the embedder.
pub const TECHNIQUE_UDP: &str = "udp";
pub const TECHNIQUE_LISTEN: &str = "listen";
pub const TECHNIQUE_NETLINK: &str = "netlink";
pub const TECHNIQUE_PACKET_CAPTURE: &str = "packet-capture";
pub const TECHNIQUE_DIRECT_DNS: &str = "direct-dns";

/// Ports that carry name resolution: DNS, DNS over TLS and QUIC, mDNS, LLMNR.
pub const RESOLVER_PORTS: &[u16] = &[53, 853, 5353, 5355];

/// Public recursive resolvers that also serve DNS over HTTPS or TLS.
const PUBLIC_RESOLVERS: &[&str] = &[
    // Google
    "8.8.8.8",
    "8.8.4.4",
    "2001:4860:4860::8888",
    "2001:4860:4860::8844",
    // Cloudflare
    "1.1.1.1",
    "1.0.0.1",
    "1.1.1.2",
    "1.0.0.2",
    "1.1.1.3",
    "1.0.0.3",
    "2606:4700:4700::1111",
    "2606:4700:4700::1001",
    "2606:4700:4700::1112",
    "2606:4700:4700::1002",
    "2606:4700:4700::1113",
    "2606:4700:4700::1003",
    // Quad9
    "9.9.9.9",
    "149.112.112.112",
    "9.9.9.10",
    "149.112.112.10",
    "9.9.9.11",
    "149.112.112.11",
    "2620:fe::fe",
    "2620:fe::9",
    "2620:fe::10",
    "2620:fe::11",
    // OpenDNS
    "208.67.222.222",
    "208.67.220.220",
    "208.67.222.123",
    "208.67.220.123",
    "2620:119:35::35",
    "2620:119:53::53",
    // AdGuard
    "94.140.14.14",
    "94.140.15.15",
    "94.140.14.15",
    "94.140.15.16",
    "2a10:50c0::ad1:ff",
    "2a10:50c0::ad2:ff",
    // CleanBrowsing, Control D, Mullvad, DNS.SB, Hurricane Electric, NextDNS anycast
    "185.228.168.9",
    "185.228.169.9",
    "185.228.168.168",
    "185.228.169.168",
    "76.76.2.0",
    "76.76.10.0",
    "76.76.2.1",
    "194.242.2.2",
    "194.242.2.3",
    "185.222.222.222",
    "45.11.45.11",
    "74.82.42.42",
    "45.90.28.0",
    "45.90.30.0",
    // Alibaba, DNSPod, Yandex
    "223.5.5.5",
    "223.6.6.6",
    "119.29.29.29",
    "1.12.12.12",
    "77.88.8.8",
    "77.88.8.1",
];

/// Names that serve DNS over HTTPS or TLS, and their subdomains.
const RESOLVER_HOSTS: &[&str] = &[
    "dns.google",
    "dns.google.com",
    "dns64.dns.google",
    "cloudflare-dns.com",
    "one.one.one.one",
    "1dot1dot1dot1.cloudflare-dns.com",
    "dns.cloudflare.com",
    "quad9.net",
    "dns.quad9.net",
    "doh.opendns.com",
    "dns.opendns.com",
    "dns.umbrella.com",
    "dns.adguard.com",
    "dns.adguard-dns.com",
    "dns.nextdns.io",
    "doh.cleanbrowsing.org",
    "dns.controld.com",
    "freedns.controld.com",
    "dns.mullvad.net",
    "doh.mullvad.net",
    "doh.dns.sb",
    "dns.alidns.com",
    "doh.pub",
    "dot.pub",
    "common.dot.dns.yandex.net",
    "ordns.he.net",
    "doh.libredns.gr",
    "dns.switch.ch",
    "doh.ffmuc.net",
    "dns0.eu",
    "resolver2.dns.watch",
];

/// Answers no host rule pins: private, shared, loopback and unique-local ranges. A rule
/// for them must be a CIDR.
const PRIVATE_ANSWERS: &[&str] = &[
    "10.0.0.0/8",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "100.64.0.0/10",
    "127.0.0.0/8",
    "198.18.0.0/15",
    "::1/128",
    "fc00::/7",
];

/// A host rule, as Anchrix writes it.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostRule {
    pub host: String,
    #[serde(default)]
    pub include_subdomains: bool,
}

/// The policy document. Unknown fields are refused, so nothing in it is silently ignored.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Document {
    #[serde(default)]
    version: Option<u32>,
    #[serde(default)]
    allow_hosts: Vec<HostRule>,
    #[serde(default)]
    deny_hosts: Vec<HostRule>,
    #[serde(default)]
    allow_cidrs: Vec<String>,
    #[serde(default)]
    deny_cidrs: Vec<String>,
    #[serde(default)]
    not_before: Option<u64>,
    #[serde(default)]
    not_after: Option<u64>,
    #[serde(default)]
    techniques: Vec<String>,
    #[serde(default)]
    ports: Option<Vec<PortSpec>>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
enum PortSpec {
    One(u16),
    Range(String),
}

/// Why a policy document was not accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyError(pub String);

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PolicyError {}

fn bad(msg: impl Into<String>) -> PolicyError {
    PolicyError(msg.into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cidr {
    ip: IpAddr,
    prefix: u8,
}

impl Cidr {
    fn parse(text: &str) -> Result<Self, PolicyError> {
        let (ip, prefix) = match text.split_once('/') {
            Some((ip, prefix)) => (ip, Some(prefix)),
            None => (text, None),
        };
        let ip: IpAddr = ip
            .parse()
            .map_err(|_| bad(format!("invalid CIDR address: {text}")))?;
        // The prefix counts bits of the address as written; IPv4 carried in IPv6 is then
        // judged as IPv4 below.
        let max = if ip.is_ipv4() { 32 } else { 128 };
        let ip = canonical(ip);
        let prefix = match prefix {
            None => max,
            Some(p) if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) => {
                return Err(bad(format!("invalid CIDR prefix: {text}")));
            }
            Some(p) => p
                .parse::<u8>()
                .ok()
                .filter(|p| *p <= max)
                .ok_or_else(|| bad(format!("invalid CIDR prefix: {text}")))?,
        };
        // A mapped IPv6 block (::ffff:a.b.c.d/104) is its IPv4 block.
        let prefix = match (text.contains(':'), ip) {
            (true, IpAddr::V4(_)) => prefix
                .checked_sub(96)
                .ok_or_else(|| bad(format!("mapped CIDR wider than IPv4: {text}")))?,
            _ => prefix,
        };
        Ok(Self { ip, prefix })
    }

    fn contains(&self, ip: IpAddr) -> bool {
        match (self.ip, ip) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                let shift = 32 - u32::from(self.prefix);
                shift == 32 || u32::from(net) >> shift == u32::from(ip) >> shift
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                let shift = 128 - u32::from(self.prefix);
                shift == 128 || u128::from(net) >> shift == u128::from(ip) >> shift
            }
            _ => false,
        }
    }
}

/// Address classes no scope can grant, with the reason a denial reports.
const HARD_BLOCKS: &[(&str, &str)] = &[
    ("0.0.0.0/8", "unspecified"),
    ("::/128", "unspecified"),
    ("169.254.0.0/16", "link_local"),
    ("fe80::/10", "link_local"),
    ("100.100.100.200/32", "metadata"),
    ("192.0.0.192/32", "metadata"),
    ("fd00:ec2::254/128", "metadata"),
    ("224.0.0.0/4", "multicast"),
    ("ff00::/8", "multicast"),
    ("255.255.255.255/32", "broadcast"),
    ("2002::/16", "ipv6_transition"),
    ("2001::/32", "ipv6_transition"),
    ("64:ff9b:1::/48", "ipv6_transition"),
    ("fec0::/10", "ipv6_transition"),
];

/// IPv4 carried in IPv6 is judged as IPv4: mapped (`::ffff:a.b.c.d`), compatible
/// (`::a.b.c.d`, not `::` or `::1`) and the NAT64 well-known prefix (`64:ff9b::/96`).
pub fn canonical(ip: IpAddr) -> IpAddr {
    let IpAddr::V6(v6) = ip else { return ip };
    if let Some(v4) = v6.to_ipv4_mapped() {
        return IpAddr::V4(v4);
    }
    let bits = u128::from(v6);
    let low = Ipv4Addr::from((bits & 0xffff_ffff) as u32);
    if bits >> 32 == 0 && bits > 1 {
        return IpAddr::V4(low);
    }
    if bits >> 32 == 0x0064_ff9b_0000_0000_0000_0000 {
        return IpAddr::V4(low);
    }
    ip
}

fn is_loopback(ip: IpAddr) -> bool {
    ip.is_loopback()
}

/// A lowercase DNS name without its trailing dot, or `None` when it is not one.
pub fn normal_name(name: &str) -> Option<String> {
    let name = name.strip_suffix('.').unwrap_or(name).to_ascii_lowercase();
    let ok = !name.is_empty()
        && name.len() <= 253
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        });
    ok.then_some(name)
}

/// `name` is `host` or a subdomain of it (a label boundary, not a bare suffix).
fn is_or_under(name: &str, host: &str) -> bool {
    name == host || is_under(name, host)
}

/// `name` is a strict subdomain of `host`.
fn is_under(name: &str, host: &str) -> bool {
    name.len() > host.len()
        && name.as_bytes()[name.len() - host.len() - 1] == b'.'
        && name.ends_with(host)
}

fn host_matches(rule: &HostRule, name: &str) -> bool {
    name == rule.host || (rule.include_subdomains && is_under(name, &rule.host))
}

#[derive(Debug)]
struct Rules {
    allow_hosts: Vec<HostRule>,
    deny_hosts: Vec<HostRule>,
    allow_cidrs: Vec<Cidr>,
    deny_cidrs: Vec<Cidr>,
    not_before: Option<u64>,
    not_after: Option<u64>,
    techniques: BTreeSet<String>,
    ports: Option<Vec<(u16, u16)>>,
}

fn host_rules(list: Vec<HostRule>, which: &str) -> Result<Vec<HostRule>, PolicyError> {
    list.into_iter()
        .map(|rule| {
            if rule.host.parse::<IpAddr>().is_ok() {
                return Err(bad(format!(
                    "{which}: {} is an address; use a CIDR rule",
                    rule.host
                )));
            }
            let host = normal_name(&rule.host)
                .ok_or_else(|| bad(format!("{which}: invalid host {:?}", rule.host)))?;
            Ok(HostRule { host, ..rule })
        })
        .collect()
}

impl Rules {
    fn compile(doc: Document) -> Result<Self, PolicyError> {
        if doc.version.is_some_and(|v| v != 1) {
            return Err(bad("unsupported policy version"));
        }
        if let (Some(a), Some(b)) = (doc.not_before, doc.not_after)
            && a > b
        {
            return Err(bad("notBefore is after notAfter"));
        }
        let cidrs = |list: Vec<String>| -> Result<Vec<Cidr>, PolicyError> {
            list.iter().map(|c| Cidr::parse(c)).collect()
        };
        let ports = doc
            .ports
            .map(|specs| {
                specs
                    .into_iter()
                    .map(|spec| match spec {
                        PortSpec::One(p) => Ok((p, p)),
                        PortSpec::Range(text) => {
                            let (a, b) = text.split_once('-').unwrap_or((&text, &text));
                            match (a.trim().parse::<u16>(), b.trim().parse::<u16>()) {
                                (Ok(a), Ok(b)) if a <= b => Ok((a, b)),
                                _ => Err(bad(format!("invalid port range: {text}"))),
                            }
                        }
                    })
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?;
        Ok(Self {
            allow_hosts: host_rules(doc.allow_hosts, "allowHosts")?,
            deny_hosts: host_rules(doc.deny_hosts, "denyHosts")?,
            allow_cidrs: cidrs(doc.allow_cidrs)?,
            deny_cidrs: cidrs(doc.deny_cidrs)?,
            not_before: doc.not_before,
            not_after: doc.not_after,
            techniques: doc.techniques.into_iter().collect(),
            ports,
        })
    }

    fn has(&self, technique: &str) -> bool {
        self.techniques.contains(technique)
    }
}

/// One refused operation, as the embedder reads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Denial {
    /// Counts every denial of the session, those dropped from the queue included.
    pub seq: u64,
    pub time_ms: u64,
    /// `connect`, `bind`, `dns`, `netlink` or `packet`.
    pub operation: &'static str,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<IpAddr>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// The name asked about, or the names the address was answered for.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
    pub policy_sha256: String,
}

type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;
type Sink = Arc<dyn Fn(&Denial) + Send + Sync>;

/// Options the embedder sets beside the policy document.
#[derive(Clone, Default)]
pub struct ScopeOptions {
    /// Guest addresses that reach the host itself, such as the gateway alias of the
    /// host's loopback. Always refused.
    pub host_aliases: Vec<IpAddr>,
    /// The namespace's own DNS servers ([`wlk_vnet::NetConfig::dns_server`]). Port 53 on
    /// them is refused here without a denial, so the network admits it as DNS only and the
    /// names asked are judged by [`NetworkPolicy::allows_domain`].
    pub dns_servers: Vec<IpAddr>,
    /// Milliseconds since the Unix epoch. The system clock when unset.
    pub clock: Option<Clock>,
    /// Called with each denial as it happens, outside the policy's locks.
    pub sink: Option<Sink>,
}

impl fmt::Debug for ScopeOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScopeOptions")
            .field("host_aliases", &self.host_aliases)
            .field("dns_servers", &self.dns_servers)
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct Log {
    seq: u64,
    dropped: u64,
    queue: VecDeque<Denial>,
}

/// The policy as the network sees it. Cheap to clone: clones share pins and the log.
#[derive(Clone)]
pub struct ScopePolicy(Arc<Inner>);

struct Inner {
    digest_hex: String,
    rules: Rules,
    hard_blocks: Vec<(Cidr, &'static str)>,
    resolvers: Vec<IpAddr>,
    private_answers: Vec<Cidr>,
    host_aliases: Vec<IpAddr>,
    dns_servers: Vec<IpAddr>,
    clock: Clock,
    sink: Option<Sink>,
    pins: Mutex<HashMap<IpAddr, BTreeSet<String>>>,
    log: Mutex<Log>,
}

impl fmt::Debug for ScopePolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScopePolicy")
            .field("sha256", &self.0.digest_hex)
            .finish_non_exhaustive()
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn system_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// What a check found wrong, before it becomes a [`Denial`].
struct Refusal {
    reason: String,
    hosts: Vec<String>,
}

fn refuse(reason: impl Into<String>) -> Refusal {
    Refusal {
        reason: reason.into(),
        hosts: Vec::new(),
    }
}

impl ScopePolicy {
    /// Accepts `bytes` only when they hash to `sha256` (lowercase or uppercase hex) and
    /// parse as a policy document.
    pub fn new(bytes: &[u8], sha256: &str, options: ScopeOptions) -> Result<Self, PolicyError> {
        if bytes.len() > MAX_POLICY_BYTES {
            return Err(bad("policy document too large"));
        }
        let digest: [u8; 32] = Sha256::digest(bytes).into();
        let digest_hex = hex(&digest);
        if !sha256.eq_ignore_ascii_case(&digest_hex) {
            return Err(bad(format!(
                "policy SHA-256 mismatch: document hashes to {digest_hex}"
            )));
        }
        // serde would also accept a struct written as a JSON array; only an object is a policy.
        if bytes.trim_ascii_start().first() != Some(&b'{') {
            return Err(bad("invalid policy: not a JSON object"));
        }
        let doc: Document =
            serde_json::from_slice(bytes).map_err(|e| bad(format!("invalid policy: {e}")))?;
        let rules = Rules::compile(doc)?;
        Ok(Self(Arc::new(Inner {
            digest_hex,
            rules,
            hard_blocks: HARD_BLOCKS
                .iter()
                .map(|(block, why)| Cidr::parse(block).map(|c| (c, *why)))
                .collect::<Result<_, _>>()?,
            resolvers: PUBLIC_RESOLVERS
                .iter()
                .map(|ip| ip.parse().map(canonical))
                .collect::<Result<_, _>>()
                .map_err(|_| bad("built-in resolver table"))?,
            private_answers: PRIVATE_ANSWERS
                .iter()
                .map(|c| Cidr::parse(c))
                .collect::<Result<_, _>>()?,
            host_aliases: options.host_aliases.into_iter().map(canonical).collect(),
            dns_servers: options.dns_servers.into_iter().map(canonical).collect(),
            clock: options.clock.unwrap_or_else(|| Arc::new(system_ms)),
            sink: options.sink,
            pins: Mutex::new(HashMap::new()),
            log: Mutex::new(Log::default()),
        })))
    }

    /// The approved digest, lowercase hex.
    pub fn sha256(&self) -> &str {
        &self.0.digest_hex
    }

    /// Techniques named by the policy.
    pub fn techniques(&self) -> impl Iterator<Item = &str> {
        self.0.rules.techniques.iter().map(String::as_str)
    }

    /// Denials since the last drain, oldest first, and how many were dropped from a full
    /// queue (their sequence numbers are missing).
    pub fn drain_denials(&self) -> (Vec<Denial>, u64) {
        let mut log = lock(&self.0.log);
        let dropped = std::mem::take(&mut log.dropped);
        (log.queue.drain(..).collect(), dropped)
    }

    /// Every denial so far, the dropped ones included.
    pub fn denial_count(&self) -> u64 {
        lock(&self.0.log).seq
    }

    /// The names an address was answered with in this session.
    pub fn pinned_hosts(&self, ip: IpAddr) -> Vec<String> {
        lock(&self.0.pins)
            .get(&canonical(ip))
            .map(|names| names.iter().cloned().collect())
            .unwrap_or_default()
    }

    fn record(
        &self,
        operation: &'static str,
        refusal: Refusal,
        transport: Option<PolicyTransport>,
        address: Option<IpAddr>,
        port: Option<u16>,
    ) {
        let denial = {
            let mut log = lock(&self.0.log);
            log.seq += 1;
            let denial = Denial {
                seq: log.seq,
                time_ms: (self.0.clock)(),
                operation,
                reason: refusal.reason,
                transport: transport.map(|t| match t {
                    PolicyTransport::Tcp => "tcp",
                    PolicyTransport::Udp => "udp",
                }),
                address,
                port,
                hosts: refusal.hosts,
                policy_sha256: self.0.digest_hex.clone(),
            };
            if log.queue.len() >= MAX_QUEUED_DENIALS {
                log.queue.pop_front();
                log.dropped += 1;
            }
            log.queue.push_back(denial.clone());
            denial
        };
        if let Some(sink) = &self.0.sink {
            sink(&denial);
        }
    }

    /// Step 1: the time window, rechecked on every call.
    fn current(&self) -> Result<&Rules, Refusal> {
        let now = (self.0.clock)();
        let rules = &self.0.rules;
        if rules.not_before.is_some_and(|t| now < t) {
            return Err(refuse("before_not_before"));
        }
        if rules.not_after.is_some_and(|t| now > t) {
            return Err(refuse("after_not_after"));
        }
        Ok(rules)
    }

    fn hard_block(&self, ip: IpAddr) -> Option<&'static str> {
        if self.0.host_aliases.contains(&ip) {
            return Some("host_alias");
        }
        self.0
            .hard_blocks
            .iter()
            .find(|(block, _)| block.contains(ip))
            .map(|(_, why)| *why)
    }

    fn check_connect(&self, addr: SocketAddr, transport: PolicyTransport) -> Result<(), Refusal> {
        let rules = self.current()?;
        let ip = canonical(addr.ip());
        if is_loopback(ip) {
            return Ok(());
        }
        if let Some(why) = self.hard_block(ip) {
            return Err(refuse(format!("hard_blocked_{why}")));
        }
        if RESOLVER_PORTS.contains(&addr.port()) && !rules.has(TECHNIQUE_DIRECT_DNS) {
            return Err(refuse("resolver_refused"));
        }
        if self.0.resolvers.contains(&ip)
            && !rules
                .allow_cidrs
                .iter()
                .any(|c| c.ip == ip && c.prefix == if ip.is_ipv4() { 32 } else { 128 })
        {
            return Err(refuse("resolver_refused"));
        }
        if transport == PolicyTransport::Udp && !rules.has(TECHNIQUE_UDP) {
            return Err(refuse("udp_not_allowed"));
        }
        if let Some(ports) = &rules.ports
            && !ports.iter().any(|(a, b)| (*a..=*b).contains(&addr.port()))
        {
            return Err(refuse("port_not_allowed"));
        }
        let hosts = self.pinned_hosts(ip);
        let with_hosts = |reason: &str| Refusal {
            reason: reason.into(),
            hosts: hosts.clone(),
        };
        if rules.deny_cidrs.iter().any(|c| c.contains(ip)) {
            return Err(with_hosts("deny_cidr"));
        }
        if hosts
            .iter()
            .any(|h| rules.deny_hosts.iter().any(|r| host_matches(r, h)))
        {
            return Err(with_hosts("deny_host"));
        }
        let by_host = hosts
            .iter()
            .any(|h| rules.allow_hosts.iter().any(|r| host_matches(r, h)));
        if by_host || rules.allow_cidrs.iter().any(|c| c.contains(ip)) {
            return Ok(());
        }
        Err(with_hosts(if hosts.is_empty() {
            "not_in_scope"
        } else {
            "host_not_in_scope"
        }))
    }

    fn check_bind(&self, addr: SocketAddr) -> Result<(), Refusal> {
        let rules = self.current()?;
        if is_loopback(canonical(addr.ip())) || rules.has(TECHNIQUE_LISTEN) {
            Ok(())
        } else {
            Err(refuse("listen_not_allowed"))
        }
    }

    fn check_domain(&self, domain: &str) -> Result<(), Refusal> {
        let rules = self.current()?;
        let Some(name) = normal_name(domain) else {
            return Err(refuse("invalid_name"));
        };
        let named = |reason: &str| Refusal {
            reason: reason.into(),
            hosts: vec![name.clone()],
        };
        if name.ends_with(".in-addr.arpa") || name.ends_with(".ip6.arpa") {
            return Err(named("reverse_lookup"));
        }
        if rules.deny_hosts.iter().any(|r| host_matches(r, &name)) {
            return Err(named("deny_host"));
        }
        let resolver = RESOLVER_HOSTS.iter().any(|h| is_or_under(&name, h));
        if resolver && !rules.allow_hosts.iter().any(|r| r.host == name) {
            return Err(named("resolver_refused"));
        }
        if rules.allow_hosts.iter().any(|r| host_matches(r, &name)) {
            return Ok(());
        }
        Err(named("host_not_in_scope"))
    }

    fn technique(&self, technique: &str, reason: &str) -> Result<(), Refusal> {
        if self.current()?.has(technique) {
            Ok(())
        } else {
            Err(refuse(reason))
        }
    }
}

impl NetworkPolicy for ScopePolicy {
    fn allows_socket(&self, addr: SocketAddr, direction: PolicyDirection) -> bool {
        self.allows_transport(addr, direction, PolicyTransport::Tcp)
    }

    fn allows_transport(
        &self,
        addr: SocketAddr,
        direction: PolicyDirection,
        transport: PolicyTransport,
    ) -> bool {
        if direction == PolicyDirection::Outbound
            && addr.port() == 53
            && self.0.dns_servers.contains(&canonical(addr.ip()))
        {
            return false;
        }
        let (operation, result) = match direction {
            PolicyDirection::Outbound => ("connect", self.check_connect(addr, transport)),
            PolicyDirection::Inbound => ("bind", self.check_bind(addr)),
        };
        result
            .map_err(|r| {
                self.record(
                    operation,
                    r,
                    Some(transport),
                    Some(addr.ip()),
                    Some(addr.port()),
                )
            })
            .is_ok()
    }

    fn allows_domain(&self, domain: &str) -> bool {
        self.check_domain(domain)
            .map_err(|r| self.record("dns", r, None, None, None))
            .is_ok()
    }

    fn resolved_domain(&self, domain: &str, addrs: &[IpAddr]) {
        let Some(name) = normal_name(domain) else {
            return;
        };
        // A private, loopback or blocked answer for a public name is a rebinding attempt
        // unless a CIDR rule grants that address itself.
        let rules = &self.0.rules;
        let (pinnable, rebound): (Vec<IpAddr>, Vec<IpAddr>) =
            addrs.iter().copied().map(canonical).partition(|&ip| {
                let internal = self.hard_block(ip).is_some()
                    || self.0.private_answers.iter().any(|c| c.contains(ip));
                !internal || rules.allow_cidrs.iter().any(|c| c.contains(ip))
            });
        for ip in rebound {
            self.record(
                "dns",
                Refusal {
                    reason: "rebinding_refused".into(),
                    hosts: vec![name.clone()],
                },
                None,
                Some(ip),
                None,
            );
        }
        let full = {
            let mut pins = lock(&self.0.pins);
            let mut full = false;
            for ip in pinnable {
                if pins.len() >= MAX_PINNED_ADDRESSES && !pins.contains_key(&ip) {
                    full = true;
                    continue;
                }
                pins.entry(ip).or_default().insert(name.clone());
            }
            full
        };
        if full {
            self.record(
                "dns",
                Refusal {
                    reason: "pin_table_full".into(),
                    hosts: vec![name],
                },
                None,
                None,
                None,
            );
        }
    }

    fn allows_netlink(&self) -> bool {
        self.technique(TECHNIQUE_NETLINK, "netlink_not_allowed")
            .map_err(|r| self.record("netlink", r, None, None, None))
            .is_ok()
    }

    fn allows_packet(&self) -> bool {
        self.technique(TECHNIQUE_PACKET_CAPTURE, "packet_not_allowed")
            .map_err(|r| self.record("packet", r, None, None, None))
            .is_ok()
    }
}
