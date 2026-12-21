//! SEC-17b: cost of scope decisions on a real namespace, beside an allow-all policy.
//! Prints one JSON object of latency percentiles per operation. Each sample times one
//! `connect()` on a fresh socket (the policy runs, then routing fails with no backend) or
//! one `allows_domain` call. `baseline_*` operations use an allow-all policy; `scope_*`
//! use [`ScopePolicy`] with a small document, `large_*` with 1,000 host and 1,000 CIDR rules.
use sha2::{Digest, Sha256};
use std::{
    fmt::Write as _,
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Instant,
};
use wlk_policy::scope::{ScopeOptions, ScopePolicy};
use wlk_vnet::{Domain, Net, NetConfig, Network, NetworkPolicy, PolicyDirection, SocketKind};

#[derive(Debug)]
struct AllowAll;

impl NetworkPolicy for AllowAll {
    fn allows_socket(&self, _: SocketAddr, _: PolicyDirection) -> bool {
        true
    }
    fn allows_domain(&self, _: &str) -> bool {
        true
    }
    fn resolved_domain(&self, _: &str, _: &[IpAddr]) {}
}

const SMALL: &str = r#"{
  "allowHosts": [{"host": "target.example", "includeSubdomains": true}],
  "denyHosts": [{"host": "admin.target.example", "includeSubdomains": true}],
  "allowCidrs": ["198.51.100.0/24", "2001:db8:10::/48"],
  "denyCidrs": ["198.51.100.66/32"],
  "techniques": ["http"]
}"#;

fn large() -> String {
    let mut hosts = String::new();
    let mut cidrs = String::new();
    for i in 0..1000 {
        let _ = write!(
            hosts,
            r#"{{"host": "h{i}.scope.example", "includeSubdomains": true}},"#
        );
        let _ = write!(cidrs, r#""10.{}.{}.0/24","#, i / 256, i % 256);
    }
    format!(
        r#"{{"allowHosts": [{hosts}{{"host": "target.example", "includeSubdomains": true}}],
            "allowCidrs": [{cidrs}"198.51.100.0/24"], "techniques": ["http"]}}"#
    )
}

fn scope(doc: &str) -> ScopePolicy {
    let sha: String = Sha256::digest(doc.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let config = NetConfig::host_default();
    let options = ScopeOptions {
        host_aliases: config.host_loopback_alias.into_iter().collect(),
        dns_servers: config.dns_server,
        ..ScopeOptions::default()
    };
    ScopePolicy::new(doc.as_bytes(), &sha, options).unwrap_or_else(|e| panic!("{e}"))
}

fn stats(mut ns: Vec<u128>) -> String {
    ns.sort_unstable();
    let pick = |q: f64| ns[((ns.len() as f64 - 1.0) * q).round() as usize];
    let mean = ns.iter().sum::<u128>() as f64 / ns.len() as f64;
    format!(
        r#"{{"n":{},"p50_ns":{},"p95_ns":{},"p99_ns":{},"mean_ns":{:.1}}}"#,
        ns.len(),
        pick(0.50),
        pick(0.95),
        pick(0.99),
        mean
    )
}

fn time(samples: usize, mut op: impl FnMut()) -> String {
    let mut times = Vec::with_capacity(samples);
    for i in 0..samples + 1_000 {
        let start = Instant::now();
        op();
        if i >= 1_000 {
            times.push(start.elapsed().as_nanos());
        }
    }
    stats(times)
}

fn connects(net: &Net, samples: usize, kind: SocketKind, target: &str) -> String {
    let target: SocketAddr = target.parse().unwrap_or_else(|_| unreachable!());
    let mut times = Vec::with_capacity(samples);
    for i in 0..samples + 1_000 {
        let Ok(socket) = net.socket(Domain::Inet, kind, 0, 0) else {
            panic!("socket")
        };
        let start = Instant::now();
        let _ = socket.connect(target);
        if i >= 1_000 {
            times.push(start.elapsed().as_nanos());
        }
    }
    stats(times)
}

fn main() {
    let samples: usize = std::env::args()
        .nth(1)
        .and_then(|n| n.parse().ok())
        .unwrap_or(20_000);
    let mut out = Vec::new();
    let net_with = |policy: Arc<dyn NetworkPolicy>| {
        let mut config = NetConfig::host_default();
        config.policy = Some(policy);
        Net::new(config, None)
    };

    let base = net_with(Arc::new(AllowAll));
    out.push((
        "baseline_tcp_connect".to_string(),
        connects(&base, samples, SocketKind::Stream, "198.51.100.7:443"),
    ));
    out.push((
        "baseline_udp_connect".to_string(),
        connects(&base, samples, SocketKind::Datagram, "198.51.100.7:443"),
    ));

    for (prefix, doc) in [("scope", SMALL.to_string()), ("large", large())] {
        let policy = scope(&doc);
        policy.resolved_domain(
            "www.target.example",
            &["203.0.113.9".parse().unwrap_or_else(|_| unreachable!())],
        );
        let net = net_with(Arc::new(policy.clone()));
        let label = |what: &str| format!("{prefix}_{what}");
        out.push((
            label("tcp_allowed_cidr"),
            connects(&net, samples, SocketKind::Stream, "198.51.100.7:443"),
        ));
        out.push((
            label("tcp_allowed_pinned_host"),
            connects(&net, samples, SocketKind::Stream, "203.0.113.9:443"),
        ));
        out.push((
            label("tcp_denied_out_of_scope"),
            connects(&net, samples, SocketKind::Stream, "192.0.2.1:443"),
        ));
        out.push((
            label("tcp_denied_metadata"),
            connects(&net, samples, SocketKind::Stream, "169.254.169.254:80"),
        ));
        out.push((
            label("udp_denied"),
            connects(&net, samples, SocketKind::Datagram, "198.51.100.7:443"),
        ));
        out.push((
            label("dns_allowed"),
            time(samples, || {
                std::hint::black_box(policy.allows_domain("api.target.example"));
            }),
        ));
        // Keep the denial queue bounded: drain as it fills.
        out.push((
            label("dns_denied"),
            time(samples, || {
                std::hint::black_box(policy.allows_domain("evil.example"));
                if policy.denial_count().is_multiple_of(1024) {
                    policy.drain_denials();
                }
            }),
        ));
        policy.drain_denials();
    }
    let body: Vec<String> = out.iter().map(|(k, v)| format!(r#""{k}":{v}"#)).collect();
    println!("{{{}}}", body.join(","));
}
