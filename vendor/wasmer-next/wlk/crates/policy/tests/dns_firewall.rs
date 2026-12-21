//! SEC-20a: the guest resolves names only through the namespace, judged per name. Other
//! resolvers, DNS over HTTPS and TLS, and DNS rebinding to internal addresses are refused.

use sha2::{Digest, Sha256};
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
};
use wlk_abi::Errno;
use wlk_policy::scope::{ScopeOptions, ScopePolicy};
use wlk_vnet::{
    Domain, Net, NetConfig, Network, NetworkPolicy, PolicyDirection::*, PolicyTransport::*,
    SocketKind,
};

fn a(s: &str) -> SocketAddr {
    s.parse().unwrap()
}

fn ip(s: &str) -> IpAddr {
    s.parse().unwrap()
}

fn policy(doc: &str) -> ScopePolicy {
    let sha: String = Sha256::digest(doc.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let config = NetConfig::host_default();
    ScopePolicy::new(
        doc.as_bytes(),
        &sha,
        ScopeOptions {
            host_aliases: config.host_loopback_alias.into_iter().collect(),
            dns_servers: config.dns_server,
            ..ScopeOptions::default()
        },
    )
    .unwrap()
}

fn last_reason(p: &ScopePolicy) -> String {
    p.drain_denials()
        .0
        .pop()
        .map(|d| d.reason)
        .unwrap_or_default()
}

/// A scope that covers whole public blocks, the way a broad engagement might.
const BROAD: &str = r#"{
  "allowHosts": [{"host": "target.example", "includeSubdomains": true},
                 {"host": "google", "includeSubdomains": true},
                 {"host": "com", "includeSubdomains": true},
                 {"host": "net", "includeSubdomains": true},
                 {"host": "io", "includeSubdomains": true}],
  "allowCidrs": ["0.0.0.0/1", "128.0.0.0/1", "2000::/3"],
  "techniques": ["udp"]
}"#;

#[test]
fn other_resolvers_and_resolution_ports_are_refused() {
    let p = policy(BROAD);
    for addr in [
        "198.51.100.7:53",
        "198.51.100.7:853",
        "198.51.100.7:5353",
        "198.51.100.7:5355",
        "[2001:db8::1]:53",
    ] {
        assert!(!p.allows_transport(a(addr), Outbound, Udp), "udp {addr}");
        assert_eq!(last_reason(&p), "resolver_refused", "{addr}");
        assert!(!p.allows_transport(a(addr), Outbound, Tcp), "tcp {addr}");
        assert_eq!(last_reason(&p), "resolver_refused", "{addr}");
    }
    // DNS over HTTPS to well-known resolvers, on any port and in any encoding, even
    // inside an allowed block.
    for addr in [
        "8.8.8.8:443",
        "1.1.1.1:443",
        "9.9.9.9:443",
        "[2606:4700:4700::1111]:443",
        "[::ffff:8.8.4.4]:443",
        "[64:ff9b::101:101]:443",
        "208.67.222.222:8443",
    ] {
        assert!(!p.allows_transport(a(addr), Outbound, Tcp), "{addr}");
        assert_eq!(last_reason(&p), "resolver_refused", "{addr}");
    }
    // An ordinary address in the same blocks is still in scope.
    assert!(p.allows_transport(a("8.8.8.9:443"), Outbound, Tcp));
}

#[test]
fn doh_and_dot_names_are_refused_even_under_subdomain_rules() {
    let p = policy(BROAD);
    for name in [
        "dns.google",
        "DNS.Google.",
        "cloudflare-dns.com",
        "mozilla.cloudflare-dns.com",
        "chrome.cloudflare-dns.com",
        "dns.quad9.net",
        "abc123.dns.nextdns.io",
    ] {
        assert!(!p.allows_domain(name), "{name}");
        assert_eq!(last_reason(&p), "resolver_refused", "{name}");
    }
    assert!(p.allows_domain("mail.google"));
    assert!(p.allows_domain("example.com"));
    assert!(p.allows_domain("www.target.example"));
}

#[test]
fn an_exact_rule_can_grant_a_resolver() {
    let p = policy(
        r#"{"allowHosts": [{"host": "dns.google"}],
            "allowCidrs": ["8.8.8.8/32", "::ffff:1.1.1.1/128"],
            "techniques": ["direct-dns", "udp"]}"#,
    );
    assert!(p.allows_domain("dns.google"));
    assert!(p.allows_transport(a("8.8.8.8:443"), Outbound, Tcp));
    assert!(p.allows_transport(a("8.8.8.8:53"), Outbound, Udp));
    assert!(p.allows_transport(a("1.1.1.1:853"), Outbound, Tcp));
    // The exact rules do not widen: neighbours and other names stay refused.
    assert!(!p.allows_transport(a("8.8.4.4:443"), Outbound, Tcp));
    assert!(!p.allows_domain("x.dns.google"));
}

#[test]
fn rebinding_answers_are_not_pinned() {
    let p = policy(
        r#"{"allowHosts": [{"host": "target.example", "includeSubdomains": true}],
            "allowCidrs": ["10.20.0.0/16"]}"#,
    );
    let answers = [
        ip("203.0.113.9"),
        ip("10.0.0.5"),
        ip("192.168.1.1"),
        ip("172.16.4.4"),
        ip("100.64.0.1"),
        ip("127.0.0.1"),
        ip("::ffff:169.254.169.254"),
        ip("fd12::1"),
        ip("10.0.2.2"),
        ip("10.20.1.1"),
    ];
    p.resolved_domain("app.target.example", &answers);
    let refused: Vec<IpAddr> = p
        .drain_denials()
        .0
        .into_iter()
        .inspect(|d| {
            assert_eq!(d.reason, "rebinding_refused");
            assert_eq!(d.hosts, ["app.target.example"]);
        })
        .filter_map(|d| d.address)
        .collect();
    assert_eq!(
        refused,
        [
            ip("10.0.0.5"),
            ip("192.168.1.1"),
            ip("172.16.4.4"),
            ip("100.64.0.1"),
            ip("127.0.0.1"),
            ip("169.254.169.254"),
            ip("fd12::1"),
            ip("10.0.2.2"),
        ]
    );
    // The public answer is pinned and reachable by name; internal ones are not.
    assert_eq!(p.pinned_hosts(ip("203.0.113.9")), ["app.target.example"]);
    assert!(p.allows_transport(a("203.0.113.9:443"), Outbound, Tcp));
    assert!(p.pinned_hosts(ip("10.0.0.5")).is_empty());
    assert!(!p.allows_transport(a("10.0.0.5:443"), Outbound, Tcp));
    assert!(!p.allows_transport(a("192.168.1.1:443"), Outbound, Tcp));
    // An internal answer the scope grants by CIDR is pinned and reachable.
    assert_eq!(p.pinned_hosts(ip("10.20.1.1")), ["app.target.example"]);
    assert!(p.allows_transport(a("10.20.1.1:443"), Outbound, Tcp));
}

#[test]
fn the_namespace_resolver_stays_usable_and_others_fail_with_eperm() {
    let p = policy(BROAD);
    let mut config = NetConfig::host_default();
    let dns = config.dns_server[0];
    config.policy = Some(Arc::new(p.clone()));
    let net = Net::new(config, None);
    let udp = || {
        net.socket(Domain::Inet, SocketKind::Datagram, 0, 0)
            .unwrap()
    };
    let tcp = || net.socket(Domain::Inet, SocketKind::Stream, 0, 0).unwrap();

    assert_ne!(udp().connect(SocketAddr::new(dns, 53)), Err(Errno::EPERM));
    assert_ne!(tcp().connect(SocketAddr::new(dns, 53)), Err(Errno::EPERM));
    assert_eq!(udp().connect(a("8.8.8.8:53")), Err(Errno::EPERM));
    assert_eq!(tcp().connect(a("1.1.1.1:443")), Err(Errno::EPERM));
    assert_eq!(tcp().connect(a("198.51.100.7:853")), Err(Errno::EPERM));
    let reasons: Vec<String> = p.drain_denials().0.into_iter().map(|d| d.reason).collect();
    assert_eq!(reasons, ["resolver_refused"; 3]);
}
