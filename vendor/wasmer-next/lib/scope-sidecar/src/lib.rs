//! `unified-scope`: run commands in a WASIX sandbox whose network is confined to a
//! digest-bound scope ([`ScopePolicy`]), driven over JSON Lines. See `PROTOCOL.md`.
//!
//! One process holds one session: `start` checks the policy against its SHA-256 and builds
//! the sandbox (host network, the policy installed as its rules, the work folder mounted
//! read-write at [`GUEST_WORKDIR`]); `run` executes one command at a time and streams its
//! output; every refusal the policy makes is streamed as a `denial` event as it happens.

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    sync::mpsc,
    task::JoinHandle,
};
use wasmer_sdk::{
    AutoPublish, ExitReason, MountMode, PackageSource, ProcessHandle, Sandbox, Stdio, Wasmer,
    net::Network,
};
use wlk_policy::scope::{Denial, ScopeOptions, ScopePolicy};
use wlk_vnet::NetConfig;

/// The wire protocol this build speaks.
pub const PROTOCOL: u32 = 1;
/// Where the host work folder appears in the guest, and the default working directory.
pub const GUEST_WORKDIR: &str = "/work";
/// Packages loaded when `start` names none.
pub const DEFAULT_PACKAGES: &[&str] =
    &["python/python@=3.13.20", "wasmer/bash", "wasmer/coreutils"];
/// Techniques a policy may name that this sandbox never grants: route them to an OS sandbox.
pub const REFUSED_TECHNIQUES: &[&str] = &["raw-socket", "raw-ip", "icmp"];
/// Largest chunk of guest output carried by one `output` event.
const CHUNK: usize = 16 * 1024;

/// Where downloaded packages and compiled modules are kept between sessions:
/// `UNIFIED_SCOPE_CACHE`, else `$XDG_CACHE_HOME/unified-scope`, else `~/.cache/unified-scope`.
#[must_use]
pub fn default_cache_dir() -> PathBuf {
    let env = |k| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    env("UNIFIED_SCOPE_CACHE")
        .or_else(|| env("XDG_CACHE_HOME").map(|d| d.join("unified-scope")))
        .or_else(|| env("HOME").map(|d| d.join(".cache").join("unified-scope")))
        .unwrap_or_else(|| PathBuf::from(".wasmer"))
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum Request {
    #[serde(rename_all = "camelCase")]
    Start {
        protocol: Option<u32>,
        policy: Option<String>,
        policy_base64: Option<String>,
        policy_sha256: String,
        workdir: PathBuf,
        packages: Option<Vec<String>>,
    },
    Run(RunRequest),
    Cancel {
        id: String,
    },
    Shutdown,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RunRequest {
    id: String,
    argv: Option<Vec<String>>,
    shell: Option<String>,
    python: Option<String>,
    cwd: Option<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    stdin: Option<String>,
    timeout_ms: Option<u64>,
}

type Out = mpsc::UnboundedSender<Value>;

fn error(id: Option<&str>, code: &str, message: impl std::fmt::Display) -> Value {
    json!({"type": "error", "id": id, "code": code, "message": message.to_string()})
}

/// The run in flight: its id, the handle to stop it once spawned, and whether it was cancelled.
struct Slot {
    id: String,
    handle: Option<ProcessHandle>,
    cancelled: Arc<AtomicBool>,
}

#[derive(Default)]
struct Shared {
    /// Tags the denials the policy reports with the run that caused them.
    current: Mutex<Option<String>>,
    running: Mutex<Option<Slot>>,
}

struct Session {
    sandbox: Sandbox,
    policy: ScopePolicy,
}

/// Serve one session: read requests from `input`, write events to `output`, until
/// `shutdown` or end of input. A run still going is killed first; `bye` is the last event.
pub async fn serve<R, W>(input: R, output: W, wasmer: Wasmer) -> std::io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
    let writer = tokio::spawn(async move {
        let mut output = output;
        while let Some(event) = rx.recv().await {
            let mut line = serde_json::to_vec(&event).expect("events serialize");
            line.push(b'\n');
            output.write_all(&line).await?;
            output.flush().await?;
            // The policy's sink holds a sender for as long as the sandbox lives, so the
            // channel never closes on its own: `bye` is the last event.
            if event["type"] == "bye" {
                break;
            }
        }
        Ok::<_, std::io::Error>(())
    });
    let shared = Arc::new(Shared::default());
    let mut session: Option<Arc<Session>> = None;
    let mut task: Option<JoinHandle<()>> = None;
    let mut lines = BufReader::new(input).lines();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let request = match serde_json::from_str::<Request>(&line) {
            Ok(r) => r,
            Err(e) => {
                let _ = tx.send(error(None, "bad_request", e));
                continue;
            }
        };
        match request {
            Request::Start {
                protocol,
                policy,
                policy_base64,
                policy_sha256,
                workdir,
                packages,
            } => {
                if session.is_some() {
                    let _ = tx.send(error(None, "bad_request", "a session is already started"));
                    continue;
                }
                let started = start(
                    &wasmer,
                    &shared,
                    &tx,
                    protocol,
                    policy,
                    policy_base64,
                    &policy_sha256,
                    &workdir,
                    packages,
                )
                .await;
                match started {
                    Ok(s) => {
                        let techniques: Vec<&str> = s.policy.techniques().collect();
                        let refused: Vec<&str> = techniques
                            .iter()
                            .copied()
                            .filter(|t| REFUSED_TECHNIQUES.contains(t))
                            .collect();
                        let _ = tx.send(json!({
                            "type": "started",
                            "protocol": PROTOCOL,
                            "policySha256": s.policy.sha256(),
                            "techniques": techniques,
                            "refusedTechniques": refused,
                            "guestWorkdir": GUEST_WORKDIR,
                        }));
                        session = Some(Arc::new(s));
                    }
                    Err((code, message)) => {
                        let _ = tx.send(error(None, code, message));
                    }
                }
            }
            Request::Run(run) => {
                let Some(s) = session.clone() else {
                    let _ = tx.send(error(Some(&run.id), "not_started", "send start first"));
                    continue;
                };
                let cancelled = Arc::new(AtomicBool::new(false));
                {
                    let mut slot = shared.running.lock().unwrap();
                    if slot.is_some() {
                        let _ = tx.send(error(Some(&run.id), "busy", "a run is in progress"));
                        continue;
                    }
                    *slot = Some(Slot {
                        id: run.id.clone(),
                        handle: None,
                        cancelled: cancelled.clone(),
                    });
                }
                if let Some(done) = task.take() {
                    let _ = done.await;
                }
                task = Some(tokio::spawn(execute(
                    s,
                    shared.clone(),
                    tx.clone(),
                    run,
                    cancelled,
                )));
            }
            Request::Cancel { id } => {
                let slot = shared.running.lock().unwrap();
                match slot.as_ref().filter(|s| s.id == id) {
                    Some(s) => {
                        s.cancelled.store(true, Ordering::SeqCst);
                        if let Some(h) = &s.handle {
                            h.kill();
                        }
                    }
                    None => {
                        let _ = tx.send(error(Some(&id), "unknown_run", "no such run in progress"));
                    }
                }
            }
            Request::Shutdown => break,
        }
    }
    if let Some(s) = shared.running.lock().unwrap().as_ref() {
        s.cancelled.store(true, Ordering::SeqCst);
        if let Some(h) = &s.handle {
            h.kill();
        }
    }
    if let Some(done) = task.take() {
        let _ = done.await;
    }
    let denials = session.as_ref().map_or(0, |s| s.policy.denial_count());
    let _ = tx.send(json!({"type": "bye", "denials": denials}));
    drop(tx);
    writer.await.expect("writer task")
}

#[allow(clippy::too_many_arguments)]
async fn start(
    wasmer: &Wasmer,
    shared: &Arc<Shared>,
    tx: &Out,
    protocol: Option<u32>,
    policy: Option<String>,
    policy_base64: Option<String>,
    sha256: &str,
    workdir: &Path,
    packages: Option<Vec<String>>,
) -> Result<Session, (&'static str, String)> {
    let bad = |m: String| ("bad_request", m);
    if protocol.is_some_and(|p| p != PROTOCOL) {
        return Err(bad(format!(
            "unsupported protocol; this build speaks {PROTOCOL}"
        )));
    }
    let bytes = match (policy, policy_base64) {
        (Some(text), None) => text.into_bytes(),
        (None, Some(b64)) => B64
            .decode(b64.as_bytes())
            .map_err(|e| bad(format!("policyBase64: {e}")))?,
        _ => return Err(bad("send exactly one of policy and policyBase64".into())),
    };
    if !workdir.is_absolute() || !workdir.is_dir() {
        return Err(bad(format!(
            "workdir must be an existing absolute directory: {}",
            workdir.display()
        )));
    }
    let net = NetConfig::host_default();
    let (sink_tx, sink_shared) = (tx.clone(), shared.clone());
    let options = ScopeOptions {
        host_aliases: net.host_loopback_alias.into_iter().collect(),
        dns_servers: net.dns_server.clone(),
        clock: None,
        sink: Some(Arc::new(move |d: &Denial| {
            let id = sink_shared.current.lock().unwrap().clone();
            let _ = sink_tx.send(json!({"type": "denial", "id": id, "denial": d}));
        })),
    };
    let policy = ScopePolicy::new(&bytes, sha256, options).map_err(|e| {
        let code = if e.0.contains("SHA-256 mismatch") {
            "digest_mismatch"
        } else {
            "policy_rejected"
        };
        (code, e.0)
    })?;
    let mut builder = wasmer.sandboxes().create();
    let names = packages.unwrap_or_else(|| DEFAULT_PACKAGES.iter().map(|p| (*p).into()).collect());
    for name in names {
        let local = name.ends_with(".webc") || name.starts_with('/') || name.starts_with("./");
        builder = builder.package(if local {
            PackageSource::path(name)
        } else {
            name.into()
        });
    }
    let sandbox = builder
        .mount_host_dir(GUEST_WORKDIR, workdir, MountMode::ReadWrite)
        .network(Network::host())
        .network_rules(Arc::new(policy.clone()))
        .auto_publish(AutoPublish::Off)
        .await
        .map_err(|e| ("start_failed", e.to_string()))?;
    Ok(Session { sandbox, policy })
}

async fn execute(
    session: Arc<Session>,
    shared: Arc<Shared>,
    tx: Out,
    run: RunRequest,
    cancelled: Arc<AtomicBool>,
) {
    let id = run.id.clone();
    let before = session.policy.denial_count();
    *shared.current.lock().unwrap() = Some(id.clone());
    let outcome = spawn_and_wait(&session.sandbox, &shared, &tx, run, &cancelled).await;
    *shared.current.lock().unwrap() = None;
    shared.running.lock().unwrap().take();
    // The policy's own queue only backs `drain_denials`; the sink already streamed them.
    let _ = session.policy.drain_denials();
    let denials = session.policy.denial_count() - before;
    let _ = tx.send(match outcome {
        Ok((code, reason)) => {
            json!({"type": "exit", "id": id, "code": code, "reason": reason, "denials": denials})
        }
        Err((code, message)) => error(Some(&id), code, message),
    });
}

async fn spawn_and_wait(
    sandbox: &Sandbox,
    shared: &Shared,
    tx: &Out,
    run: RunRequest,
    cancelled: &AtomicBool,
) -> Result<(i32, &'static str), (&'static str, String)> {
    let bad = |m: &str| ("bad_request", m.to_owned());
    let argv = match (run.argv, run.shell, run.python) {
        (Some(argv), None, None) if !argv.is_empty() => argv,
        (None, Some(script), None) => vec!["bash".into(), "-c".into(), script],
        (None, None, Some(code)) => vec!["python".into(), "-c".into(), code],
        _ => return Err(bad("send exactly one of a non-empty argv, shell or python")),
    };
    let stdin = run
        .stdin
        .map(|b| B64.decode(b.as_bytes()))
        .transpose()
        .map_err(|e| ("bad_request", format!("stdin: {e}")))?;
    let mut command = sandbox.command(argv[0].as_str());
    command
        .args(&argv[1..])
        .current_dir(run.cwd.as_deref().unwrap_or(GUEST_WORKDIR))
        .stdin(if stdin.is_some() {
            Stdio::Piped
        } else {
            Stdio::Null
        })
        .stdout(Stdio::Piped)
        .stderr(Stdio::Piped);
    for (k, v) in run.env {
        command.env(k, v);
    }
    if let Some(ms) = run.timeout_ms {
        command.timeout(Duration::from_millis(ms));
    }
    let mut process = command
        .spawn()
        .await
        .map_err(|e| ("run_failed", e.to_string()))?;
    if let Some(slot) = shared.running.lock().unwrap().as_mut() {
        slot.handle = Some(process.handle());
    }
    // A cancel that came before the handle existed.
    if cancelled.load(Ordering::SeqCst) {
        let _ = process.kill();
    }
    let feed = stdin.zip(process.take_stdin()).map(|(bytes, mut w)| {
        tokio::spawn(async move {
            let _ = w.write_all(&bytes).await;
            let _ = w.close().await;
        })
    });
    let out = pump(process.take_stdout(), "stdout", &run.id, tx);
    let err = pump(process.take_stderr(), "stderr", &run.id, tx);
    let (_, _, waited) = tokio::join!(out, err, process.wait());
    if let Some(feed) = feed {
        feed.abort();
    }
    let output = waited.map_err(|e| ("run_failed", e.to_string()))?;
    let reason = match output.reason {
        ExitReason::Exited => "exited",
        ExitReason::TimedOut => "timeout",
        _ if cancelled.load(Ordering::SeqCst) => "cancelled",
        _ => "signaled",
    };
    Ok((output.status.code(), reason))
}

async fn pump(stream: Option<impl AsyncRead + Unpin>, name: &str, id: &str, tx: &Out) {
    let Some(mut stream) = stream else { return };
    let mut buf = vec![0; CHUNK];
    while let Ok(n @ 1..) = stream.read(&mut buf).await {
        let _ = tx.send(
            json!({"type": "output", "id": id, "stream": name, "data": B64.encode(&buf[..n])}),
        );
    }
}
