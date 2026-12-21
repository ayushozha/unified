//! Gate 3 for SEC-17c: guest-observed TCP connect latency, timed inside a Python guest.
//!
//! `baseline_guest_connect`: a host-network sandbox with no rules. `scope_guest_connect`:
//! the same connect through the sidecar, confined by `ScopePolicy` to the target's /32.
//! `scope_guest_connect_denied`: a connect the policy refuses. Prints JSON per operation.
//! Usage: `sidecar_bench [connects per operation]` (Unix; packages come from the cache).

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    net::{IpAddr, TcpListener, UdpSocket},
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use wasmer_sdk::{Wasmer, WasmerConfig, net::Network};

const PYTHON: &str = "python/python@=3.13.20";
const SCRIPT: &str = r#"
import json, socket, sys, time
host, port, n, denied = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), sys.argv[4] == "1"
def run(target):
    out = []
    for _ in range(n):
        s = socket.socket(); t = time.perf_counter_ns()
        try: s.connect(target)
        except OSError: pass
        out.append(time.perf_counter_ns() - t); s.close()
    return out
res = {"connect": run((host, port))}
if denied: res["denied"] = run(("198.51.100.20", port))
print(json.dumps(res))
"#;

fn stats(mut samples: Vec<u64>) -> Value {
    samples.drain(..samples.len() / 10); // warm-up
    samples.sort_unstable();
    let at = |q: f64| samples[((samples.len() - 1) as f64 * q).round() as usize];
    let mean = samples.iter().sum::<u64>() / samples.len() as u64;
    json!({"n": samples.len(), "p50_ns": at(0.5), "p95_ns": at(0.95), "p99_ns": at(0.99), "mean_ns": mean})
}

fn samples(v: &Value) -> Vec<u64> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_u64().unwrap())
        .collect()
}

fn sha(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[tokio::main]
async fn main() {
    let n: usize = std::env::args().nth(1).map_or(2000, |a| a.parse().unwrap());
    let probe = UdpSocket::bind("0.0.0.0:0").unwrap();
    probe.connect("192.0.2.1:9").unwrap();
    let ip: IpAddr = probe.local_addr().unwrap().ip();
    let listener = TcpListener::bind((ip, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || for _ in listener.incoming() {});
    let args = |denied: &str| {
        vec![
            ip.to_string(),
            port.to_string(),
            n.to_string(),
            denied.into(),
        ]
    };
    let mut config = WasmerConfig::default();
    config.cache.root = unified_scope::default_cache_dir();
    let wasmer = Wasmer::with_config(config).unwrap();
    let mut ops = BTreeMap::new();

    let work = tempfile::tempdir().unwrap();
    std::fs::write(work.path().join("bench.py"), SCRIPT).unwrap();
    let plain = wasmer
        .sandboxes()
        .create()
        .package(PYTHON)
        .file("bench.py", SCRIPT)
        .network(Network::host())
        .await
        .unwrap();
    let out = plain
        .command("python")
        .arg("/workspace/bench.py")
        .args(args("0"))
        .run()
        .await
        .unwrap();
    let res: Value = serde_json::from_str(out.stdout.text().unwrap().trim()).unwrap();
    ops.insert("baseline_guest_connect", stats(samples(&res["connect"])));

    let policy = format!(r#"{{"allowCidrs": ["{ip}/32"], "ports": [{port}]}}"#);
    let (mut input, server_in) = tokio::io::duplex(1 << 20);
    let (server_out, output) = tokio::io::duplex(1 << 22);
    tokio::spawn(unified_scope::serve(server_in, server_out, wasmer));
    let mut events = BufReader::new(output).lines();
    let mut send = async |v: Value| input.write_all(format!("{v}\n").as_bytes()).await.unwrap();
    send(json!({"type": "start", "policy": policy, "policySha256": sha(&policy), "workdir": work.path(),
        "packages": [PYTHON]})).await;
    let argv: Vec<String> = ["python".into(), "/work/bench.py".into()]
        .into_iter()
        .chain(args("1"))
        .collect();
    send(json!({"type": "run", "id": "b", "argv": argv})).await;
    let mut stdout = vec![];
    while let Some(line) = events.next_line().await.unwrap() {
        let e: Value = serde_json::from_str(&line).unwrap();
        match e["type"].as_str().unwrap() {
            "output" if e["stream"] == "stdout" => {
                stdout.extend(B64.decode(e["data"].as_str().unwrap()).unwrap())
            }
            "exit" | "error" if e["id"] == "b" || e["type"] == "error" => break,
            _ => {}
        }
    }
    let res: Value = serde_json::from_slice(&stdout).expect("bench output");
    ops.insert("scope_guest_connect", stats(samples(&res["connect"])));
    ops.insert("scope_guest_connect_denied", stats(samples(&res["denied"])));
    println!("{}", serde_json::to_string(&ops).unwrap());
}
