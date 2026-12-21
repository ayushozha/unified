//! Time one TCP and one UDP `connect` admission under an allow-all embedder policy.
//! Prints one JSON object. Used by `benchmarks/security/egress_admission.py` (SEC-17a);
//! it only uses API that predates SEC-17a, so the same file measures both sides.
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Instant,
};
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

fn main() {
    let samples: usize = std::env::args()
        .nth(1)
        .and_then(|n| n.parse().ok())
        .unwrap_or(20_000);
    let mut config = NetConfig::host_default();
    config.policy = Some(Arc::new(AllowAll));
    let net = Net::new(config, None);
    let target: SocketAddr = "192.0.2.1:443".parse().unwrap_or_else(|_| unreachable!());
    let mut out = Vec::new();
    for (name, kind) in [("tcp", SocketKind::Stream), ("udp", SocketKind::Datagram)] {
        let mut times = Vec::with_capacity(samples);
        for i in 0..samples + 1_000 {
            let Ok(socket) = net.socket(Domain::Inet, kind, 0, 0) else {
                panic!("socket")
            };
            let start = Instant::now();
            let _ = socket.connect(target);
            let took = start.elapsed().as_nanos();
            if i >= 1_000 {
                times.push(took);
            }
        }
        out.push(format!(r#""{name}":{}"#, stats(times)));
    }
    println!("{{{}}}", out.join(","));
}
