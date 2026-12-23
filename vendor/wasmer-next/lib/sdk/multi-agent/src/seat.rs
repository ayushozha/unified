//! One world: a sandbox and the guest process the host drives over stdio.
use crate::Error;
use serde_json::Value;
use std::time::Duration;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    time::{Instant, timeout, timeout_at},
};
use wasmer_sdk::{Package, Process, ProcessStdin, ProcessStdout, Sandbox, SandboxBuilder, Stdio};

/// Longest reply line taken from a guest, which may be hostile.
const MAX_REPLY: u64 = 1 << 20;
/// How much of a dead guest's stderr goes into its fault.
const STDERR_TAIL: usize = 2048;
/// How long a killed guest gets to finish before its fault is reported without its stderr.
const REAP: Duration = Duration::from_secs(1);

const GUEST_LIBRARY: &str = include_str!("unified_agents.py");

/// The program of one world.
#[derive(Clone, Debug)]
pub struct World {
    package: Package,
    source: String,
}

impl World {
    /// Python source for the `python` command of `package`. It can import `unified_agents`,
    /// the guest side of the protocol.
    #[must_use]
    pub fn python(package: Package, source: impl Into<String>) -> Self {
        Self {
            package,
            source: source.into(),
        }
    }
}

/// Why a world stopped taking part: a failure of the world, never a score.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum Fault {
    #[error("the world exited: {0}")]
    Crashed(String),
    #[error("no answer before the deadline")]
    TimedOut,
    #[error("the world broke the protocol: {0}")]
    Protocol(String),
}

impl Fault {
    /// A stable word for logs and `info` dictionaries.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Crashed(_) => "crashed",
            Self::TimedOut => "timed_out",
            Self::Protocol(_) => "protocol",
        }
    }
}

struct Live {
    process: Process,
    input: ProcessStdin,
    output: BufReader<ProcessStdout>,
}

pub(crate) struct Seat {
    pub name: String,
    sandbox: Sandbox,
    live: Option<Live>,
    /// A request was sent and its reply not read, which outlives a dropped [`Self::ask`].
    asking: bool,
    /// A killed process whose sockets may still be open.
    dying: Option<Process>,
}

impl Seat {
    /// `builder` carries the world's network.
    pub async fn new(name: String, world: World, builder: SandboxBuilder) -> Result<Self, Error> {
        let sandbox = builder
            .package(world.package)
            .file("unified_agents.py", GUEST_LIBRARY)
            .file("world.py", world.source)
            // Set order depends on the hash seed, which Python otherwise takes from the host.
            .env("PYTHONHASHSEED", "0")
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .await?;
        Ok(Self {
            name,
            sandbox,
            live: None,
            asking: false,
            dying: None,
        })
    }

    pub fn is_live(&self) -> bool {
        self.live.is_some()
    }

    /// Starts the guest if it is not running, after its predecessor has gone.
    pub async fn start(&mut self, deadline: Instant) -> Result<(), Error> {
        if self.asking {
            // Its next reply would answer the abandoned request.
            self.bury(Fault::TimedOut).await;
        }
        if self.live.is_some() {
            return Ok(());
        }
        if let Some(old) = &mut self.dying
            && timeout_at(deadline, old.wait()).await.is_err()
        {
            return Err(Error::Start {
                agent: self.name.clone(),
                fault: Fault::TimedOut,
            });
        }
        self.dying = None;
        let mut process = self
            .sandbox
            .command("python")
            .arg("/workspace/world.py")
            .stdin(Stdio::Piped)
            .stdout(Stdio::Piped)
            .spawn()
            .await?;
        let pipes = (process.take_stdin(), process.take_stdout());
        let (Some(input), Some(output)) = pipes else {
            return Err(std::io::Error::other("the guest has no pipes").into());
        };
        self.live = Some(Live {
            process,
            input,
            output: BufReader::new(output),
        });
        Ok(())
    }

    /// Sends one request and reads its reply. A world that does not answer properly before
    /// `deadline` is killed, so a late reply can never be taken for the next one.
    pub async fn ask(&mut self, request: &Value, deadline: Instant) -> Result<Value, Fault> {
        let Some(live) = self.live.as_mut() else {
            return Err(Fault::Crashed("not running".into()));
        };
        self.asking = true;
        let fault = match timeout_at(deadline, exchange(live, request)).await {
            Ok(Ok(reply)) => {
                self.asking = false;
                return Ok(reply);
            }
            Ok(Err(fault)) => fault,
            Err(_) => Fault::TimedOut,
        };
        Err(self.bury(fault).await)
    }

    async fn bury(&mut self, fault: Fault) -> Fault {
        self.asking = false;
        let Some(live) = self.live.take() else {
            return fault;
        };
        let process = self.dying.insert(live.process);
        // A guest that exited has its own status; killing it now would replace it.
        if !matches!(fault, Fault::Crashed(_)) {
            let _ = process.kill();
        }
        let ended = timeout(REAP, process.wait()).await;
        // It closed its output and still runs, or is slow to die.
        let _ = process.kill();
        match (fault, ended) {
            (Fault::Crashed(_), Ok(Ok(output))) => {
                let stderr = String::from_utf8_lossy(output.stderr.bytes());
                let start = stderr.ceil_char_boundary(stderr.len().saturating_sub(STDERR_TAIL));
                let code = output.status.code();
                Fault::Crashed(format!("code {code}: {}", stderr[start..].trim()))
            }
            (fault, _) => fault,
        }
    }

    pub async fn close(&mut self) -> Result<(), Error> {
        self.live = None;
        self.dying = None;
        Ok(self.sandbox.close().await?)
    }
}

async fn exchange(live: &mut Live, request: &Value) -> Result<Value, Fault> {
    let gone = |_| Fault::Crashed(String::new());
    let mut line = request.to_string().into_bytes();
    line.push(b'\n');
    live.input.write_all(&line).await.map_err(gone)?;
    live.input.flush().await.map_err(gone)?;
    line.clear();
    (&mut live.output)
        .take(MAX_REPLY)
        .read_until(b'\n', &mut line)
        .await
        .map_err(gone)?;
    if line.last() != Some(&b'\n') {
        return Err(if line.len() as u64 == MAX_REPLY {
            Fault::Protocol(format!("a reply is longer than {MAX_REPLY} bytes"))
        } else {
            Fault::Crashed(String::new())
        });
    }
    let reply: Value =
        serde_json::from_slice(&line).map_err(|e| Fault::Protocol(format!("not JSON: {e}")))?;
    if reply.is_object() {
        Ok(reply)
    } else {
        Err(Fault::Protocol("a reply is not a JSON object".into()))
    }
}
