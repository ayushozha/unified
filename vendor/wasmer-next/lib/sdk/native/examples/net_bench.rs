//! Measures what the network layers cost a guest: TCP connections per second, TCP bytes
//! per second, and UDP datagrams per second, over `host()` and over each layer. Each
//! number is the fastest of a few runs less a short run's, which leaves start-up out.
//!
//! ```text
//! cargo run --release -p wasmer-sdk --example net_bench [NAME]
//! ```
//!
//! With `NAME`, only the networks whose name has it in are measured. A connection to a
//! sniffed port is held while its name is read, so the guest's `connect` returns before
//! the real one is made: that row's connections per second are not comparable.

use std::{
    fmt::Write as _,
    io::Read,
    net::{SocketAddr, TcpListener, UdpSocket},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use wasmer_sdk::{
    CacheConfig, PackageSource, Result, Wasmer, WasmerConfig,
    net::{ConnectVerdict, Network, Policy, Sniff},
};

const IMPORTS: &str = r#"
  (import "wasixv2" "socket" (func $socket (param i32 i32 i32) (result i32)))
  (import "wasixv2" "connect" (func $connect (param i32 i32 i32) (result i32)))
  (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
  (import "wasixv2" "sendto" (func $sendto (param i32 i32 i32 i32 i32 i32) (result i32)))
  (import "wasixv2" "close" (func $close (param i32) (result i32)))
  (import "wasixv2" "exit_group" (func $exit (param i32)))
"#;

const HELPERS: &str = r"
  (func $check (param $value i32) (param $step i32) (result i32)
    (if (i32.lt_s (local.get $value) (i32.const 0))
      (then (call $exit (i32.or (i32.shl (local.get $step) (i32.const 8))
                                (i32.sub (i32.const 0) (local.get $value)))) unreachable))
    (local.get $value))
  (func $write_all (param $fd i32) (param $at i32) (param $length i32)
    (local $done i32)
    (block $end (loop $more
      (br_if $end (i32.ge_u (local.get $done) (local.get $length)))
      (local.set $done (i32.add (local.get $done)
        (call $check (call $write (local.get $fd)
          (i32.add (local.get $at) (local.get $done))
          (i32.sub (local.get $length) (local.get $done))) (i32.const 3))))
      (br $more))))
";

/// The head every TCP connection starts with, so that a sniffing policy reads a name.
const HEAD: &[u8] = b"POST /bench HTTP/1.1\r\nHost: bench.test\r\n\r\n";

fn sockaddr(address: SocketAddr) -> String {
    let SocketAddr::V4(address) = address else {
        unreachable!()
    };
    let mut bytes = vec![2, 0];
    bytes.extend_from_slice(&address.port().to_be_bytes());
    bytes.extend_from_slice(&address.ip().octets());
    bytes.extend_from_slice(&[0; 8]);
    escaped(&bytes)
}

/// `bytes` as a WAT string's escapes.
fn escaped(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "\\{byte:02x}");
        out
    })
}

fn module(peer: SocketAddr, body: &str) -> Vec<u8> {
    let head = escaped(HEAD);
    wat::parse_str(format!(
        r#"(module {IMPORTS} (memory (export "memory") 2)
             (data (i32.const 16) "{}")
             (data (i32.const 256) "{head}")
             {HELPERS}
             (func (export "_start") (local $fd i32) (local $i i32) {body}))"#,
        sockaddr(peer)
    ))
    .expect("the bench guest parses")
}

/// `count` connections, each writing the head and closing.
fn connects(peer: SocketAddr, count: u32) -> Vec<u8> {
    module(
        peer,
        &format!(
            r"(block $end (loop $more
                 (br_if $end (i32.ge_u (local.get $i) (i32.const {count})))
                 (local.set $fd (call $check (call $socket (i32.const 2) (i32.const 1) (i32.const 0)) (i32.const 1)))
                 (drop (call $check (call $connect (local.get $fd) (i32.const 16) (i32.const 16)) (i32.const 2)))
                 (call $write_all (local.get $fd) (i32.const 256) (i32.const {}))
                 (drop (call $close (local.get $fd)))
                 (local.set $i (i32.add (local.get $i) (i32.const 1)))
                 (br $more)))
               (call $exit (i32.const 0)) unreachable",
            HEAD.len()
        ),
    )
}

/// One connection that writes the head, then `chunks` chunks of 64 KiB.
fn bulk(peer: SocketAddr, chunks: u32) -> Vec<u8> {
    module(
        peer,
        &format!(
            r"(local.set $fd (call $check (call $socket (i32.const 2) (i32.const 1) (i32.const 0)) (i32.const 1)))
               (drop (call $check (call $connect (local.get $fd) (i32.const 16) (i32.const 16)) (i32.const 2)))
               (call $write_all (local.get $fd) (i32.const 256) (i32.const {}))
               (block $end (loop $more
                 (br_if $end (i32.ge_u (local.get $i) (i32.const {chunks})))
                 (call $write_all (local.get $fd) (i32.const 65536) (i32.const 65536))
                 (local.set $i (i32.add (local.get $i) (i32.const 1)))
                 (br $more)))
               (drop (call $close (local.get $fd)))
               (call $exit (i32.const 0)) unreachable",
            HEAD.len()
        ),
    )
}

/// `count` datagrams of 1200 bytes to `peer` from one socket.
fn datagrams(peer: SocketAddr, count: u32) -> Vec<u8> {
    module(
        peer,
        &format!(
            r"(local.set $fd (call $check (call $socket (i32.const 2) (i32.const 2) (i32.const 0)) (i32.const 1)))
               (block $end (loop $more
                 (br_if $end (i32.ge_u (local.get $i) (i32.const {count})))
                 (drop (call $check (call $sendto (local.get $fd) (i32.const 65536) (i32.const 1200)
                   (i32.const 0) (i32.const 16) (i32.const 16)) (i32.const 4)))
                 (local.set $i (i32.add (local.get $i) (i32.const 1)))
                 (br $more)))
               (call $exit (i32.const 0)) unreachable"
        ),
    )
}

/// A TCP server on the host's loopback that reads each connection to its end.
fn tcp_server() -> (SocketAddr, Arc<AtomicU64>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let read = Arc::new(AtomicU64::new(0));
    let counted = read.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let counted = counted.clone();
            std::thread::spawn(move || {
                let mut buffer = vec![0; 1 << 16];
                while let Ok(n @ 1..) = stream.read(&mut buffer) {
                    counted.fetch_add(n as u64, Ordering::Relaxed);
                }
            });
        }
    });
    (address, read)
}

fn udp_server() -> SocketAddr {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let address = socket.local_addr().unwrap();
    std::thread::spawn(move || {
        let mut buffer = [0; 2048];
        while socket.recv_from(&mut buffer).is_ok() {}
    });
    address
}

/// Makes a fresh network of one kind for each sandbox.
type MakeNetwork = Box<dyn Fn() -> Network>;

/// The fastest of `runs` runs of `wasm` in a fresh sandbox on `network`.
async fn time(client: &Wasmer, network: &dyn Fn() -> Network, wasm: &[u8], runs: u32) -> Duration {
    let mut best = Duration::MAX;
    for _ in 0..runs {
        let sandbox = client
            .sandboxes()
            .create()
            .package(PackageSource::bytes(wasm.to_vec()))
            .network(network())
            .await
            .expect("the sandbox is made");
        let started = Instant::now();
        let output = sandbox
            .command("main")
            .output()
            .await
            .expect("the guest runs");
        let took = started.elapsed();
        assert_eq!(output.status.code(), 0, "{output:?}");
        sandbox.close().await.expect("the sandbox closes");
        best = best.min(took);
    }
    best
}

#[tokio::main(flavor = "multi_thread")]
async fn main() -> Result<()> {
    let state = tempfile::TempDir::new().unwrap();
    let client = Wasmer::with_config(WasmerConfig {
        cache: CacheConfig {
            root: state.path().join("cache"),
            ..Default::default()
        },
        ..Default::default()
    })?;
    let (tcp, _) = tcp_server();
    let udp = udp_server();
    let gateway = |address: SocketAddr| SocketAddr::from(([10, 0, 2, 2], address.port()));
    let (tcp_peer, udp_peer) = (gateway(tcp), gateway(udp));

    let pass = || Policy::new().on_connect(|_| ConnectVerdict::Pass);
    let networks: Vec<(&str, MakeNetwork)> = vec![
        ("host()", Box::new(Network::host)),
        (
            "policy: allow list",
            Box::new(|| Network::host().policy(Policy::new().allow(["127.0.0.1", "10.0.2.2"]))),
        ),
        (
            "policy: 1000-pattern allow",
            Box::new(|| {
                let mut patterns: Vec<String> = (0..1000)
                    .map(|i| format!("198.18.{}.{}/32", i / 256, i % 256))
                    .collect();
                patterns.extend(["127.0.0.1".into(), "10.0.2.2".into()]);
                Network::host().policy(Policy::new().allow(patterns))
            }),
        ),
        (
            "policy: deny list",
            Box::new(|| Network::host().policy(Policy::new().deny(["203.0.113.0/24"]))),
        ),
        (
            "policy: on_connect",
            Box::new(move || Network::host().policy(pass())),
        ),
        (
            "policy: on_connect_async",
            Box::new(|| {
                Network::host()
                    .policy(Policy::new().on_connect_async(|_| async { ConnectVerdict::Pass }))
            }),
        ),
        (
            "policy: on_connect, sniffed",
            Box::new(move || Network::host().policy(pass().sniff([(tcp.port(), Sniff::Http)]))),
        ),
        (
            "routes, other names",
            Box::new(|| Network::host().route("api.local", "http://127.0.0.1:1")),
        ),
    ];

    // macOS has 16k ephemeral ports and keeps each closed one 30 s, so all the runs
    // together stay under 12k connections.
    let (few, many) = (10, 500);
    let (bulk_few, bulk_many) = (1, 16384); // 64 KiB chunks: 1 GiB
    let (udp_few, udp_many) = (10, 100_000);
    let modules = [
        (connects(tcp_peer, few), connects(tcp_peer, many)),
        (bulk(tcp_peer, bulk_few), bulk(tcp_peer, bulk_many)),
        (datagrams(udp_peer, udp_few), datagrams(udp_peer, udp_many)),
    ];

    println!(
        "{:<30} {:>16} {:>14} {:>16}",
        "network", "TCP connects/s", "TCP MiB/s", "UDP datagrams/s"
    );
    let only = std::env::args().nth(1);
    for (name, network) in &networks {
        if only.as_deref().is_some_and(|only| !name.contains(only)) {
            continue;
        }
        let mut row = Vec::new();
        for (index, (small, large)) in modules.iter().enumerate() {
            let runs = if index == 0 { 3 } else { 5 };
            let base = time(&client, network.as_ref(), small, runs).await;
            let full = time(&client, network.as_ref(), large, runs).await;
            let spent = full.saturating_sub(base).as_secs_f64();
            row.push(match index {
                0 => f64::from(many - few) / spent,
                1 => f64::from(bulk_many - bulk_few) * 64.0 / 1024.0 / spent,
                _ => f64::from(udp_many - udp_few) / spent,
            });
        }
        println!(
            "{name:<30} {:>16.0} {:>14.0} {:>16.0}",
            row[0], row[1], row[2]
        );
    }
    client.shutdown().await
}
