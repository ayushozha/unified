//! Line-delimited JSON between the trusted trainer and one local worker.
pub(crate) mod grading;

use crate::{
    PooledPythonWorld, ThreadWorldPool,
    py_vm::{CMD_BUF_CAP, MultiInstanceWorldSnapshot},
    query_process_memory_bytes, world_fixture,
};
use grading::Vault;
use serde_json::{Value, json};
use std::{
    ffi::CStr,
    io::{self, BufRead, Read, Write},
};

// The opening, eight active lanes and up to two optional recovery points.
const SLOTS: usize = 1 + 8 + 2;
const BOOT: &str = r#"
import json,sys
sys.path.insert(0,"/testing")
from chronolab_services import Services
from chronolab_tools import Session
def open_incident(data):
    global episode
    episode=Session(Services(**json.loads(data)))
    return json.dumps({"columns":episode.app.book.columns,"horizon":episode.app.horizon}).encode()
def tool_turn(data):
    return episode.respond(data)
"#;

struct Saved {
    image: MultiInstanceWorldSnapshot,
    done: bool,
}

struct Worker {
    pool: ThreadWorldPool,
    active: PooledPythonWorld,
    clean: MultiInstanceWorldSnapshot,
    vault: Vault,
    settings: Option<Value>,
    done: bool,
    saved: [Option<Saved>; SLOTS],
    turns: u64,
}

fn reject(message: &str) -> Value {
    json!({"error":message})
}

impl Worker {
    fn new(cache: Option<&std::path::Path>) -> Result<Self, String> {
        let (mut pool, mut active) = world_fixture::service_world(cache);
        let (code, reason) = pool
            .try_exec_python(&mut active, BOOT)
            .map_err(|e| e.to_string())?;
        if code != 0 {
            return Err(format!("startup failed: {reason}"));
        }
        let clean = pool.snapshot_multi_instance(&active);
        Ok(Self {
            pool,
            active,
            clean,
            vault: Vault::new(cache)?,
            settings: None,
            done: false,
            saved: std::array::from_fn(|_| None),
            turns: 0,
        })
    }

    fn call(&mut self, name: &CStr, input: &Value) -> Result<Value, String> {
        let input = serde_json::to_vec(input).map_err(|e| e.to_string())?;
        let mut output = [0u8; CMD_BUF_CAP];
        let n = self
            .pool
            .call_bytes(&mut self.active, name, &input, &mut output)
            .map_err(|_| "guest call failed")?;
        serde_json::from_slice(&output[..n]).map_err(|_| "invalid guest return".into())
    }

    fn handle(&mut self, op: &str, arg: Value) -> Result<Value, String> {
        let result = match op {
            "stats" if arg.is_null() => {
                let (physical, rss) = query_process_memory_bytes();
                json!({
                    "memory":[physical,rss],
                    "memory_counters":crate::process_memory::COUNTERS,
                    "turns":self.turns,
                    "saved":self.saved.iter().flatten().count()
                })
            }
            "open" => {
                let settings = &arg["settings"];
                if !settings["horizon"]
                    .as_u64()
                    .is_some_and(|n| (4..=8).contains(&n))
                    || !arg["files"].is_object()
                {
                    return Ok(reject("expected an incident with four to eight turns"));
                }
                self.saved.fill_with(|| None);
                self.pool
                    .rewind_multi_instance(&mut self.active, &self.clean);
                let result = self.call(c"open_incident", &arg)?;
                self.settings = Some(settings.clone());
                self.done = false;
                result
            }
            _ if self.settings.is_none() => return Ok(reject("open an incident first")),
            "turn" if !self.done && arg.is_string() => {
                let report = self.call(c"tool_turn", &arg)?;
                self.done = report["done"].as_bool().ok_or("invalid end state")?;
                self.turns += 1;
                report
            }
            "save" | "restore" | "drop" => {
                let Some(slot) = arg
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .and_then(|n| self.saved.get_mut(n))
                else {
                    return Ok(reject("invalid checkpoint index"));
                };
                match op {
                    "save" => {
                        *slot = Some(Saved {
                            image: self.pool.snapshot_multi_instance(&self.active),
                            done: self.done,
                        })
                    }
                    "restore" => {
                        let Some(saved) = slot else {
                            return Ok(reject("empty checkpoint"));
                        };
                        self.pool
                            .rewind_multi_instance(&mut self.active, &saved.image);
                        self.done = saved.done;
                    }
                    _ => *slot = None,
                }
                Value::Null
            }
            "grade" if self.done && arg.is_null() => {
                let frozen = self.pool.snapshot_multi_instance(&self.active);
                self.vault.score(
                    &mut self.pool,
                    &frozen,
                    self.settings.as_ref().ok_or("missing settings")?,
                )?
            }
            _ => return Ok(reject("invalid command for current state")),
        };
        Ok(json!({"result":result}))
    }
}

fn next_line(input: &mut impl BufRead, buf: &mut Vec<u8>) -> io::Result<bool> {
    buf.clear();
    let size = input
        .by_ref()
        .take(CMD_BUF_CAP as u64 + 1)
        .read_until(b'\n', buf)?;
    if size > CMD_BUF_CAP || (size != 0 && buf.last() != Some(&b'\n')) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid record length or terminator",
        ));
    }
    Ok(size > 0)
}

/// Build the SEC-22 outer jail for this worker: read the fixtures, write
/// only the private scratch directory, no network.
fn jail_policy(
    scratch: Option<&std::path::Path>,
    enforcement: wasmer_outer_jail::Enforcement,
) -> Result<wasmer_outer_jail::OuterJailPolicy, String> {
    let scratch =
        scratch.ok_or("--jail requires UNIFIED_OMNI_SCRATCH so compiled code stays private")?;
    let fixtures = world_fixture::fixtures_dir()
        .canonicalize()
        .map_err(|e| format!("fixtures directory: {e}"))?;
    Ok(wasmer_outer_jail::OuterJailPolicy::new()
        .with_read_only(fixtures)
        .with_read_write(scratch)
        .with_enforcement(enforcement))
}

pub(crate) fn serve(jail: Option<wasmer_outer_jail::Enforcement>) -> Result<(), String> {
    let transcript = std::env::var_os("UNIFIED_INCIDENT_INPUT");
    let batch = transcript.is_some();
    let mut input: Box<dyn BufRead> = if let Some(path) = transcript {
        let file = std::fs::File::open(path).map_err(|_| "cannot open request file")?;
        let metadata = file.metadata().map_err(|_| "cannot inspect request file")?;
        if !metadata.is_file() || metadata.len() == 0 {
            return Err("expected a nonempty request file".into());
        }
        Box::new(io::BufReader::new(file))
    } else {
        Box::new(io::stdin().lock())
    };
    // The active world and private verifier may share artifacts within this
    // process. In a cluster never deserialize an input directory's cache.
    let scratch = std::env::var_os("UNIFIED_OMNI_SCRATCH")
        .map(|root| {
            if root.is_empty() {
                return Err(io::Error::other("empty scratch root"));
            }
            let mut builder = tempfile::Builder::new();
            builder.prefix("unified-");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                builder.permissions(std::fs::Permissions::from_mode(0o700));
            }
            builder.tempdir_in(root)
        })
        .transpose()
        .map_err(|e| format!("private scratch directory: {e}"))?;
    if let Some(enforcement) = jail {
        // Apply before any fixture is read and before any thread starts.
        let policy = jail_policy(scratch.as_ref().map(|dir| dir.path()), enforcement)?;
        let report = wasmer_outer_jail::apply(&policy).map_err(|e| format!("outer jail: {e}"))?;
        eprintln!(
            "ChronoLab worker jailed: Landlock ABI {} (enforced {}), {} seccomp instructions, {} us",
            report.landlock_abi,
            report.landlock_enforced,
            report.seccomp_instructions,
            report.setup_ns / 1000
        );
        for warning in &report.warnings {
            eprintln!("ChronoLab worker jail warning: {warning}");
        }
    }
    let mut worker = Worker::new(scratch.as_ref().map(|dir| dir.path()))?;
    let mut output = io::stdout().lock();
    let mut send = |value: Value| {
        writeln!(output, "{value}")
            .and_then(|_| output.flush())
            .map_err(|e| e.to_string())
    };
    send(json!({"ready":true,"slots":SLOTS,"max_line":CMD_BUF_CAP}))?;
    let mut line = Vec::new();
    while next_line(&mut input, &mut line).map_err(|e| e.to_string())? {
        let response = match serde_json::from_slice::<(String, Value)>(&line) {
            Ok((op, arg)) => worker.handle(&op, arg)?,
            Err(_) => reject("expected a command and argument"),
        };
        // A pipe client can handle a protocol error and continue. A batch
        // controller must see a failed job even after earlier successful turns.
        if batch && response.get("error").is_some() {
            return Err("invalid batch request".into());
        }
        send(response)?;
    }
    Ok(())
}

#[test]
fn records_are_bounded_before_parsing() {
    let mut buffer = Vec::new();
    let mut stream = &b"[]\n[]\n"[..];
    assert!(next_line(&mut stream, &mut buffer).expect("first"));
    assert_eq!(&buffer, b"[]\n");
    assert!(next_line(&mut stream, &mut buffer).expect("second"));
    assert!(!next_line(&mut stream, &mut buffer).expect("done"));
    let mut bytes = vec![b' '; CMD_BUF_CAP];
    assert!(next_line(&mut &bytes[..], &mut buffer).is_err());
    bytes.push(b'\n');
    assert!(next_line(&mut &bytes[..], &mut buffer).is_err());
    assert!(next_line(&mut &bytes[1..], &mut buffer).expect("exact"));
}
