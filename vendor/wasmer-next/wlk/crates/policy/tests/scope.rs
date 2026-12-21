//! SEC-17b: adversarial checks of the scope policy, first as the network calls it and then
//! through a real namespace (`wlk_vnet::Net`), where a refusal is the guest's `EPERM`.

use sha2::{Digest, Sha256};
use std::{
    net::{IpAddr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use wlk_abi::Errno;
use wlk_policy::scope::{Denial, ScopeOptions, ScopePolicy};
use wlk_vnet::{
    Domain, Net, NetConfig, Network, NetworkPolicy, PolicyDirection::*, PolicyTransport::*,
    SocketKind,
};

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn a(s: &str) -> SocketAddr {
    s.parse().unwrap()
}

fn ip(s: &str) -> IpAddr {
    s.parse().unwrap()
}

const NOW: u64 = 1_800_000_000_000;

const SCOPE: &str = r#"{
  "allowHosts": [{"host": "Target.Example", "includeSubdomains": true},
                 {"host": "exact.test", "includeSubdomains": false}],
  "denyHosts": [{"host": "admin.target.example", "includeSubdomains": true}],
  "allowCidrs": ["198.51.100.0/24", "2001:db8:10::/48"],
  "denyCidrs": ["198.51.100.66/32"],
  "notBefore": 1700000000000,
  "notAfter": 1900000000000,
  "techniques": ["http"]
}"#;

struct Harness {
    policy: ScopePolicy,
    clock: Arc<AtomicU64>,
    seen: Arc<Mutex<Vec<Denial>>>,
}

fn harness(doc: &str) -> Harness {
    let clock = Arc::new(AtomicU64::new(NOW));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (c, s) = (clock.clone(), seen.clone());
    let policy = ScopePolicy::new(
        doc.as_bytes(),
        &sha(doc.as_bytes()),
        ScopeOptions {
            host_aliases: vec![ip("10.0.2.2")],
            dns_servers: NetConfig::host_default().dns_server,
            clock: Some(Arc::new(move || c.load(Ordering::SeqCst))),
            sink: Some(Arc::new(move |d: &Denial| {
                s.lock().unwrap().push(d.clone())
            })),
        },
    )
    .unwrap();
    Harness {
        policy,
        clock,
        seen,
    }
}

impl Harness {
    fn tcp(&self, addr: &str) -> bool {
        self.policy.allows_transport(a(addr), Outbound, Tcp)
    }
    fn last_reason(&self) -> String {
        self.seen.lock().unwrap().last().unwrap().reason.clone()
    }
}

#[test]
fn digest_must_match_the_exact_bytes() {
    let doc = SCOPE.as_bytes();
    let wrong = sha(b"{}");
    assert!(ScopePolicy::new(doc, &wrong, ScopeOptions::default()).is_err());
    // One added space is a different approval.
    let mut edited = doc.to_vec();
    edited.push(b' ');
    assert!(ScopePolicy::new(&edited, &sha(doc), ScopeOptions::default()).is_err());
    assert!(ScopePolicy::new(doc, &sha(doc).to_uppercase(), ScopeOptions::default()).is_ok());
}

#[test]
fn ambiguous_or_unknown_documents_are_refused() {
    for doc in [
        r#"{"allowHost": []}"#,                                      // unknown key
        r#"{"allowHosts": [{"host": "a.test", "wildcard": true}]}"#, // unknown rule key
        r#"{"allowHosts": [{"host": "10.0.0.1"}]}"#,                 // address as host
        r#"{"allowHosts": [{"host": "*.a.test"}]}"#,                 // glob syntax
        r#"{"allowCidrs": ["10.0.0.0/33"]}"#,
        r#"{"allowCidrs": ["10.0.0.0/"]}"#,
        r#"{"allowCidrs": ["::ffff:10.0.0.0/64"]}"#, // mapped wider than v4
        r#"{"notBefore": 5, "notAfter": 4}"#,
        r#"{"version": 2}"#,
        r#"{"ports": ["9-1"]}"#,
        r#"[]"#,
        r#"{"denyCidrs": [], "denyCidrs": ["0.0.0.0/0"]}"#, // duplicate key
    ] {
        let bytes = doc.as_bytes();
        assert!(
            ScopePolicy::new(bytes, &sha(bytes), ScopeOptions::default()).is_err(),
            "{doc}"
        );
    }
}

#[test]
fn hosts_are_admitted_only_at_addresses_dns_pinned_for_them() {
    let h = harness(SCOPE);
    assert!(h.policy.allows_domain("www.TARGET.example."));
    assert!(h.policy.allows_domain("target.example"));
    assert!(h.policy.allows_domain("exact.test"));
    assert!(!h.policy.allows_domain("sub.exact.test"));
    assert!(!h.policy.allows_domain("eviltarget.example"));
    assert!(!h.policy.allows_domain("target.example.evil.test"));
    assert!(!h.policy.allows_domain("admin.target.example"));
    assert_eq!(h.last_reason(), "deny_host");
    assert!(!h.policy.allows_domain("4.3.2.1.in-addr.arpa"));
    assert_eq!(h.last_reason(), "reverse_lookup");

    // Before an answer the address is unknown, so the host rule cannot admit it.
    assert!(!h.tcp("203.0.113.5:443"));
    assert_eq!(h.last_reason(), "not_in_scope");
    h.policy
        .resolved_domain("www.target.example", &[ip("203.0.113.5")]);
    assert!(h.tcp("203.0.113.5:443"));
    assert!(h.tcp("[::ffff:203.0.113.5]:443"));
    // A neighbour the guest guessed is still out of scope.
    assert!(!h.tcp("203.0.113.6:443"));
}

#[test]
fn an_address_shared_with_a_denied_host_is_refused() {
    let h = harness(SCOPE);
    h.policy
        .resolved_domain("www.target.example", &[ip("203.0.113.9")]);
    assert!(h.tcp("203.0.113.9:443"));
    // Same CDN address answered for a denied name: deny wins.
    h.policy
        .resolved_domain("admin.target.example", &[ip("203.0.113.9")]);
    assert!(!h.tcp("203.0.113.9:443"));
    assert_eq!(h.last_reason(), "deny_host");
}

#[test]
fn cidr_rules_with_deny_precedence() {
    let h = harness(SCOPE);
    assert!(h.tcp("198.51.100.7:80"));
    assert!(!h.tcp("198.51.100.66:80"));
    assert_eq!(h.last_reason(), "deny_cidr");
    assert!(h.tcp("[2001:db8:10::5]:80"));
    assert!(!h.tcp("[2001:db8:11::5]:80"));
    // Pinning cannot override deny_cidr either.
    h.policy
        .resolved_domain("www.target.example", &[ip("198.51.100.66")]);
    assert!(!h.tcp("198.51.100.66:80"));
}

#[test]
fn metadata_link_local_host_alias_and_ipv6_bypasses_are_hard_blocked() {
    // Even a policy that allows everything cannot reach these.
    let h = harness(r#"{"allowCidrs": ["0.0.0.0/0", "::/0"], "techniques": ["udp"]}"#);
    for (addr, why) in [
        ("169.254.169.254:80", "hard_blocked_link_local"),
        ("[fd00:ec2::254]:80", "hard_blocked_metadata"),
        ("100.100.100.200:80", "hard_blocked_metadata"),
        ("[fe80::1]:80", "hard_blocked_link_local"),
        ("[::ffff:169.254.169.254]:80", "hard_blocked_link_local"),
        ("[::169.254.169.254]:80", "hard_blocked_link_local"),
        ("[64:ff9b::a9fe:a9fe]:80", "hard_blocked_link_local"),
        ("[2002:a9fe:a9fe::1]:80", "hard_blocked_ipv6_transition"),
        (
            "[2001:0:4136:e378:8000:63bf:3fff:fdd2]:80",
            "hard_blocked_ipv6_transition",
        ),
        ("[64:ff9b:1::1]:80", "hard_blocked_ipv6_transition"),
        ("10.0.2.2:22", "hard_blocked_host_alias"),
        ("[::ffff:10.0.2.2]:22", "hard_blocked_host_alias"),
        ("0.0.0.0:80", "hard_blocked_unspecified"),
        ("224.0.0.251:5353", "hard_blocked_multicast"),
        ("255.255.255.255:67", "hard_blocked_broadcast"),
    ] {
        assert!(!h.tcp(addr), "{addr}");
        assert_eq!(h.last_reason(), why, "{addr}");
        assert!(
            !h.policy.allows_transport(a(addr), Outbound, Udp),
            "udp {addr}"
        );
    }
    // Pinning a metadata address to an allowed name does not help (DNS rebinding).
    let h = harness(SCOPE);
    h.policy
        .resolved_domain("www.target.example", &[ip("169.254.169.254")]);
    assert!(!h.tcp("169.254.169.254:80"));
    // Guest loopback is its own namespace.
    assert!(h.tcp("127.0.0.1:8080"));
    assert!(h.tcp("[::1]:8080"));
}

#[test]
fn time_window_is_checked_on_every_call() {
    let h = harness(SCOPE);
    assert!(h.tcp("198.51.100.7:80"));
    h.clock.store(1_900_000_000_001, Ordering::SeqCst);
    assert!(!h.tcp("198.51.100.7:80"));
    assert_eq!(h.last_reason(), "after_not_after");
    assert!(!h.policy.allows_domain("target.example"));
    h.clock.store(1_600_000_000_000, Ordering::SeqCst);
    assert!(!h.tcp("198.51.100.7:80"));
    assert_eq!(h.last_reason(), "before_not_before");
}

#[test]
fn udp_listen_netlink_and_packet_need_techniques() {
    let h = harness(SCOPE);
    assert!(
        !h.policy
            .allows_transport(a("198.51.100.7:443"), Outbound, Udp)
    );
    assert_eq!(h.last_reason(), "udp_not_allowed");
    assert!(!h.policy.allows_transport(a("0.0.0.0:8080"), Inbound, Tcp));
    assert_eq!(h.last_reason(), "listen_not_allowed");
    assert!(h.policy.allows_transport(a("127.0.0.1:8080"), Inbound, Tcp));
    assert!(!h.policy.allows_netlink());
    assert!(!h.policy.allows_packet());

    let all = r#"{"allowCidrs": ["198.51.100.0/24"],
                 "techniques": ["udp", "listen", "netlink", "packet-capture"]}"#;
    let h = harness(all);
    assert!(
        h.policy
            .allows_transport(a("198.51.100.7:443"), Outbound, Udp)
    );
    assert!(h.policy.allows_transport(a("0.0.0.0:8080"), Inbound, Tcp));
    assert!(h.policy.allows_netlink());
    assert!(h.policy.allows_packet());
}

#[test]
fn ports_limit_every_destination() {
    let h = harness(r#"{"allowCidrs": ["198.51.100.0/24"], "ports": [443, "8000-8002"]}"#);
    assert!(h.tcp("198.51.100.7:443"));
    assert!(h.tcp("198.51.100.7:8002"));
    assert!(!h.tcp("198.51.100.7:22"));
    assert_eq!(h.last_reason(), "port_not_allowed");
}

#[test]
fn every_denial_is_a_structured_event() {
    let h = harness(SCOPE);
    h.policy
        .resolved_domain("www.target.example", &[ip("203.0.113.5")]);
    assert!(
        !h.policy
            .allows_transport(a("203.0.113.5:443"), Outbound, Udp)
    );
    assert!(!h.tcp("192.0.2.1:443"));
    let (denials, dropped) = h.policy.drain_denials();
    assert_eq!(dropped, 0);
    assert_eq!(denials.len(), 2);
    assert_eq!(*h.seen.lock().unwrap(), denials);
    let json = serde_json::to_value(&denials[0]).unwrap();
    assert_eq!(json["operation"], "connect");
    assert_eq!(json["reason"], "udp_not_allowed");
    assert_eq!(json["transport"], "udp");
    assert_eq!(json["address"], "203.0.113.5");
    assert_eq!(json["port"], 443);
    assert_eq!(json["timeMs"], NOW);
    assert_eq!(json["policySha256"], sha(SCOPE.as_bytes()));
    assert_eq!(json["seq"], 1);
    assert!(h.policy.drain_denials().0.is_empty());
    assert_eq!(h.policy.denial_count(), 2);
}

#[test]
fn denials_are_enforced_inside_a_real_namespace() {
    let h = harness(SCOPE);
    let mut config = NetConfig::host_default();
    config.policy = Some(Arc::new(h.policy.clone()));
    let net = Net::new(config, None);
    let tcp = || net.socket(Domain::Inet, SocketKind::Stream, 0, 0).unwrap();
    let udp = || {
        net.socket(Domain::Inet, SocketKind::Datagram, 0, 0)
            .unwrap()
    };

    assert_eq!(tcp().connect(a("169.254.169.254:80")), Err(Errno::EPERM));
    assert_eq!(tcp().connect(a("10.0.2.2:22")), Err(Errno::EPERM));
    assert_eq!(tcp().connect(a("192.0.2.1:443")), Err(Errno::EPERM));
    assert_eq!(udp().connect(a("198.51.100.7:443")), Err(Errno::EPERM));
    assert_eq!(tcp().bind(a("0.0.0.0:8080"), false), Err(Errno::EPERM));
    // Raw IP and ICMP are refused while any policy is installed.
    assert_eq!(
        net.socket(Domain::Inet, SocketKind::Raw, 255, 0).err(),
        Some(Errno::EPERM)
    );
    assert_eq!(
        net.socket(Domain::Inet, SocketKind::Datagram, 1, 0).err(),
        Some(Errno::EPERM)
    );
    // The namespace's own resolver is DNS only, judged per name, and logs no denial.
    let dns = NetConfig::host_default().dns_server[0];
    assert_ne!(udp().connect(SocketAddr::new(dns, 53)), Err(Errno::EPERM));
    assert_ne!(tcp().connect(SocketAddr::new(dns, 53)), Err(Errno::EPERM));
    assert!(
        !h.policy
            .allows_transport(SocketAddr::new(dns, 53), Outbound, Udp)
    );
    // In scope: the policy admits it; with no backend the network then fails otherwise.
    assert_ne!(tcp().connect(a("198.51.100.7:443")), Err(Errno::EPERM));
    let reasons: Vec<String> = h
        .policy
        .drain_denials()
        .0
        .into_iter()
        .map(|d| d.reason)
        .collect();
    assert_eq!(
        reasons,
        [
            "hard_blocked_link_local",
            "hard_blocked_host_alias",
            "not_in_scope",
            "udp_not_allowed",
            "listen_not_allowed",
        ]
    );
}
