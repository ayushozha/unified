//! SEC-17c: the sidecar protocol, and real WASIX guests confined to a scope.
//!
//! Tests marked `ignore` run Python and bash guests: they need the Wasmer registry once
//! (packages are cached under `unified_scope::default_cache_dir()`). Run them with
//! `cargo test -p unified-scope -- --include-ignored`. The host network is Unix-only.
#![cfg(unix)]

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{IpAddr, TcpListener, UdpSocket},
    path::Path,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines},
    time::timeout,
};
use wasmer_sdk::{Wasmer, WasmerConfig};

struct Client {
    server: Option<tokio::task::JoinHandle<std::io::Result<()>>>,
    input: DuplexStream,
    events: Lines<BufReader<DuplexStream>>,
}

impl Client {
    fn new() -> Self {
        let mut config = WasmerConfig::default();
        config.cache.root = unified_scope::default_cache_dir();
        let wasmer = Wasmer::with_config(config).unwrap();
        let (input, server_in) = tokio::io::duplex(1 << 20);
        let (server_out, output) = tokio::io::duplex(1 << 20);
        let server = tokio::spawn(unified_scope::serve(server_in, server_out, wasmer));
        Self {
            server: Some(server),
            input,
            events: BufReader::new(output).lines(),
        }
    }

    async fn send(&mut self, request: Value) {
        let mut line = request.to_string().into_bytes();
        line.push(b'\n');
        self.input.write_all(&line).await.unwrap();
    }

    async fn next(&mut self) -> Value {
        let line = timeout(Duration::from_secs(600), self.events.next_line())
            .await
            .expect("an event in time")
            .unwrap()
            .expect("the sidecar is still up");
        serde_json::from_str(&line).unwrap()
    }

    /// Every event up to and including the first one `last` accepts.
    async fn until(&mut self, last: impl Fn(&Value) -> bool) -> Vec<Value> {
        let mut seen = vec![];
        loop {
            let event = self.next().await;
            let done = last(&event);
            seen.push(event);
            if done {
                return seen;
            }
        }
    }

    /// `shutdown`, then the `bye` event; `serve` must return after it.
    async fn shutdown(&mut self) -> Value {
        self.send(json!({"type": "shutdown"})).await;
        let bye = self.next().await;
        let server = self.server.take().unwrap();
        timeout(Duration::from_secs(30), server)
            .await
            .expect("serve returns after bye")
            .unwrap()
            .unwrap();
        bye
    }

    async fn start(&mut self, policy: &str, workdir: &Path) -> Value {
        self.send(json!({"type": "start", "protocol": 1, "policy": policy,
            "policySha256": sha(policy), "workdir": workdir}))
            .await;
        self.next().await
    }
}

fn sha(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn of_type<'a>(events: &'a [Value], kind: &str) -> Vec<&'a Value> {
    events.iter().filter(|e| e["type"] == kind).collect()
}

fn stdout(events: &[Value]) -> String {
    let bytes: Vec<u8> = of_type(events, "output")
        .iter()
        .filter(|e| e["stream"] == "stdout")
        .flat_map(|e| B64.decode(e["data"].as_str().unwrap()).unwrap())
        .collect();
    String::from_utf8(bytes).unwrap()
}

fn is_exit(id: &'static str) -> impl Fn(&Value) -> bool {
    move |e| e["id"] == id && (e["type"] == "exit" || e["type"] == "error")
}

#[tokio::test(flavor = "multi_thread")]
async fn protocol_errors_leave_the_sidecar_usable() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::new();
    c.send(json!({"type": "run", "id": "r0", "python": "pass"}))
        .await;
    let e = c.next().await;
    assert_eq!(
        (&e["type"], &e["code"], &e["id"]),
        (&json!("error"), &json!("not_started"), &json!("r0"))
    );

    c.input.write_all(b"{not json\n").await.unwrap();
    assert_eq!(c.next().await["code"], "bad_request");
    c.send(json!({"type": "launch"})).await;
    assert_eq!(c.next().await["code"], "bad_request");

    let policy = r#"{"allowCidrs": ["203.0.113.0/24"]}"#;
    c.send(json!({"type": "start", "policy": policy, "policySha256": sha("{}"), "workdir": dir.path()}))
        .await;
    assert_eq!(c.next().await["code"], "digest_mismatch");
    let unknown = r#"{"allowCidrs": [], "scope": "everything"}"#;
    assert_eq!(
        c.start(unknown, dir.path()).await["code"],
        "policy_rejected"
    );
    let ip_host = r#"{"allowHosts": [{"host": "203.0.113.7"}]}"#;
    assert_eq!(
        c.start(ip_host, dir.path()).await["code"],
        "policy_rejected"
    );
    assert_eq!(
        c.start(policy, Path::new("relative/dir")).await["code"],
        "bad_request"
    );
    c.send(
        json!({"type": "start", "policy": policy, "policyBase64": B64.encode(policy),
        "policySha256": sha(policy), "workdir": dir.path()}),
    )
    .await;
    assert_eq!(c.next().await["code"], "bad_request");
    c.send(json!({"type": "cancel", "id": "nothing"})).await;
    assert_eq!(c.next().await["code"], "unknown_run");

    assert_eq!(c.shutdown().await, json!({"type": "bye", "denials": 0}));
}

/// The host's own non-loopback address, as the guest reaches it through the host network.
fn host_address() -> IpAddr {
    let probe = UdpSocket::bind("0.0.0.0:0").unwrap();
    probe.connect("192.0.2.1:9").unwrap();
    probe.local_addr().unwrap().ip()
}

/// Accepts connections on `ip`; answers a ping with a pong and an HTTP request with a
/// redirect to an address outside the scope.
fn host_server(ip: IpAddr) -> u16 {
    let listener = TcpListener::bind((ip, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut buf = [0; 1024];
            let n = stream.read(&mut buf).unwrap_or(0);
            let reply: &[u8] = if buf[..n].starts_with(b"GET ") {
                b"HTTP/1.1 302 Found\r\nLocation: http://203.0.113.10/next\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            } else {
                b"pong"
            };
            let _ = stream.write_all(reply);
        }
    });
    port
}

/// Each probe prints `name ok` or `name refused <error>`.
const PROBES: &str = r#"
import socket, urllib.request
HOST, PORT = __import__("sys").argv[1], int(__import__("sys").argv[2])
def probe(name, fn):
    try:
        fn(); print(name, "ok", flush=True)
    except Exception as e:
        print(name, "refused", type(e).__name__, flush=True)
def tcp(host, port, family=socket.AF_INET):
    def go():
        s = socket.socket(family, socket.SOCK_STREAM); s.settimeout(5)
        s.connect((host, port)); s.sendall(b"ping")
        assert s.recv(4) == b"pong"; s.close()
    return go
def udp(host, port):
    def go():
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.sendto(b"x", (host, port))
    return go
def listen():
    s = socket.socket(); s.bind(("0.0.0.0", 8080)); s.listen()
def raw():
    socket.socket(socket.AF_INET, socket.SOCK_RAW, socket.IPPROTO_ICMP)
probe("in_scope", tcp(HOST, PORT))
probe("other_port", tcp(HOST, PORT + 1))
probe("metadata", tcp("169.254.169.254", 80))
probe("metadata_v6_mapped", tcp("::ffff:169.254.169.254", 80, socket.AF_INET6))
probe("host_alias", tcp("10.0.2.2", PORT))
probe("out_of_scope", tcp("198.51.100.20", PORT))
probe("public_resolver_udp", udp("8.8.8.8", 53))
probe("doh_address", tcp("1.1.1.1", 443))
probe("doh_name", lambda: socket.getaddrinfo("dns.google", 443))
probe("name_out_of_scope", lambda: socket.getaddrinfo("not-in-scope.example", 443))
probe("listen", listen)
probe("raw_icmp", raw)
probe("redirect", lambda: urllib.request.urlopen(f"http://{HOST}:{PORT}/start", timeout=5).read())
"#;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs a Python guest; needs the Wasmer registry or a package cache"]
async fn a_python_guest_reaches_only_its_scope() {
    let ip = host_address();
    let port = host_server(ip);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("probes.py"), PROBES).unwrap();
    let policy = format!(r#"{{"allowCidrs": ["{ip}/32"], "ports": [{port}]}}"#);
    let mut c = Client::new();
    let started = c.start(&policy, dir.path()).await;
    assert_eq!(started["type"], "started", "{started}");
    assert_eq!(started["policySha256"], sha(&policy));

    c.send(json!({"type": "run", "id": "p", "argv": ["python", "/work/probes.py", ip.to_string(), port.to_string()]}))
        .await;
    let events = c.until(is_exit("p")).await;
    let exit = events.last().unwrap();
    assert_eq!(
        (&exit["type"], &exit["code"], &exit["reason"]),
        (&json!("exit"), &json!(0), &json!("exited")),
        "{events:#?}"
    );

    let out = stdout(&events);
    let verdict = |name: &str| {
        out.lines()
            .find_map(|l| l.strip_prefix(&format!("{name} ")))
            .unwrap_or_else(|| panic!("no result for {name}:\n{out}"))
            .split(' ')
            .next()
            .unwrap()
            .to_owned()
    };
    assert_eq!(verdict("in_scope"), "ok", "{out}");
    for name in [
        "other_port",
        "metadata",
        "metadata_v6_mapped",
        "host_alias",
        "out_of_scope",
        "public_resolver_udp",
        "doh_address",
        "doh_name",
        "name_out_of_scope",
        "listen",
        "raw_icmp",
        "redirect",
    ] {
        assert_eq!(verdict(name), "refused", "{name} must be refused:\n{out}");
    }

    let denials: Vec<&Value> = of_type(&events, "denial");
    assert!(denials.iter().all(|d| d["id"] == "p"));
    assert_eq!(exit["denials"], denials.len());
    let reasons: Vec<&str> = denials
        .iter()
        .map(|d| d["denial"]["reason"].as_str().unwrap())
        .collect();
    for reason in [
        "port_not_allowed",
        "hard_blocked_host_alias",
        "not_in_scope",
        "resolver_refused",
        "host_not_in_scope",
        "listen_not_allowed",
    ] {
        assert!(
            reasons.contains(&reason),
            "no {reason} denial in {reasons:?}"
        );
    }
    // The metadata address, refused as part of the link-local block it sits in.
    assert!(
        denials
            .iter()
            .any(|d| d["denial"]["address"] == "169.254.169.254"
                && d["denial"]["reason"] == "hard_blocked_link_local"),
        "{denials:#?}"
    );
    // The redirect target was judged as a new connection, by address.
    assert!(
        denials
            .iter()
            .any(|d| d["denial"]["address"] == "203.0.113.10"
                && ["not_in_scope", "port_not_allowed"]
                    .contains(&d["denial"]["reason"].as_str().unwrap())),
        "{denials:#?}"
    );
    assert!(
        denials
            .iter()
            .all(|d| d["denial"]["policySha256"] == sha(&policy))
    );

    let bye = c.shutdown().await;
    assert_eq!(bye["type"], "bye");
    assert!(bye["denials"].as_u64().unwrap() >= denials.len() as u64);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs bash and Python guests; needs the Wasmer registry or a package cache"]
async fn runs_stream_write_the_workdir_and_stop_on_cancel_or_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::new();
    assert_eq!(c.start("{}", dir.path()).await["type"], "started");

    c.send(json!({"type": "run", "id": "sh", "shell": "echo hello; echo oops >&2; read x; echo \"got $x\" > /work/out.txt; pwd",
        "stdin": B64.encode("42\n")}))
        .await;
    let events = c.until(is_exit("sh")).await;
    assert_eq!(events.last().unwrap()["code"], 0, "{events:#?}");
    assert_eq!(stdout(&events), "hello\n/work\n");
    assert!(
        of_type(&events, "output")
            .iter()
            .any(|e| e["stream"] == "stderr")
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("out.txt")).unwrap(),
        "got 42\n"
    );

    c.send(json!({"type": "run", "id": "env", "argv": ["python", "-c", "import os; print(os.environ['K'], os.getcwd())"],
        "env": {"K": "V"}, "cwd": "/tmp"}))
        .await;
    assert_eq!(stdout(&c.until(is_exit("env")).await), "V /tmp\n");

    let sleeper = "import time; print('up', flush=True); time.sleep(60)";
    c.send(json!({"type": "run", "id": "long", "python": sleeper}))
        .await;
    c.until(|e| e["type"] == "output").await;
    c.send(json!({"type": "run", "id": "second", "python": "pass"}))
        .await;
    c.send(json!({"type": "cancel", "id": "long"})).await;
    let events = c.until(is_exit("long")).await;
    assert!(
        events
            .iter()
            .any(|e| e["id"] == "second" && e["code"] == "busy"),
        "{events:#?}"
    );
    assert_eq!(events.last().unwrap()["reason"], "cancelled");

    c.send(json!({"type": "run", "id": "slow", "python": sleeper, "timeoutMs": 2000}))
        .await;
    let exit = c.until(is_exit("slow")).await.pop().unwrap();
    assert_eq!(exit["reason"], "timeout", "{exit}");

    c.send(json!({"type": "run", "id": "missing", "argv": ["no-such-command"]}))
        .await;
    let end = c.until(is_exit("missing")).await.pop().unwrap();
    assert!(end["type"] == "error" || end["code"] != 0, "{end}");

    assert_eq!(c.shutdown().await["type"], "bye");
}
