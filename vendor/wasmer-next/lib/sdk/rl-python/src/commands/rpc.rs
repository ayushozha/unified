//! One offline Python process, with a bounded request / reply pipe.
//! The guest can request any tool in the supplied map. It never supplies host code.
#[cfg(unix)]
use super::effects::EffectScope;
use super::{Runner, failure};
use pyo3::{
    exceptions::{PyPermissionError, PyRuntimeError, PyValueError},
    prelude::*,
    types::{PyBytes, PyDict},
};
use std::{collections::BTreeMap, time::Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use wasmer_sdk::{ProcessStdin, ProcessStdout, Stdio};
use wlk_policy::{Capabilities, MAX_TOOL_NAME_BYTES as MAX_NAME, valid_tool_name};
use wlk_record::{CallbackReplay, Limits, Recorder, Reply};
use wlk_syscalls::TaskId;

const MAX_CALLS: usize = 64;
const MAX_FRAME: usize = 64 * 1024;
const LIMITS: Limits = Limits {
    bytes: MAX_CALLS * (MAX_FRAME + MAX_NAME + 128),
    events: (MAX_CALLS * 2) as u32,
};
const TASK: TaskId = TaskId(1);
type Tools = BTreeMap<String, Py<PyAny>>;

/// A one-way stop signal. Share only between commands that should stop together.
#[pyclass(module = "wasmer_rl", frozen)]
pub(crate) struct RpcCancellation(tokio::sync::watch::Sender<bool>);

#[pymethods]
impl RpcCancellation {
    #[new]
    fn new() -> Self {
        Self(tokio::sync::watch::channel(false).0)
    }

    fn cancel(&self) {
        self.0.send_replace(true);
    }

    #[getter]
    fn cancelled(&self) -> bool {
        *self.0.borrow()
    }
}

async fn wait_for_stop(cancel: Option<&RpcCancellation>) {
    let Some(signal) = cancel else {
        return std::future::pending().await;
    };
    let mut listener = signal.0.subscribe();
    let _ = listener.wait_for(|stop| *stop).await;
}

struct Exchange<'a> {
    policy: Option<&'a Capabilities>,
    cancel: Option<&'a RpcCancellation>,
    tools: Tools,
    tape: Recorder,
    replay: Option<CallbackReplay<'a>>,
    #[cfg(unix)]
    effects: Option<&'a EffectScope>,
    max_calls: usize,
    max_bytes: usize,
}

fn invoke(tool: Option<&Py<PyAny>>, data: &[u8], limit: usize) -> Reply<Vec<u8>> {
    let Some(tool) = tool else {
        return Reply::Missing;
    };
    // Do not send a host traceback, object representation or exception payload to the guest.
    Python::attach(|py| {
        let output = tool.call1(py, (PyBytes::new(py, data),)).ok()?;
        let bytes = output.bind(py).cast::<PyBytes>().ok()?.as_bytes();
        (bytes.len() <= limit).then(|| Reply::Value(bytes.to_vec()))
    })
    .unwrap_or_else(|| Reply::Exception(Vec::new()))
}

impl Exchange<'_> {
    /// The ledger scope that covers this tool, when one was supplied.
    #[cfg(unix)]
    fn effect_scope(&self, tool: &str) -> Option<&EffectScope> {
        self.effects.filter(|scope| scope.covers(tool))
    }

    #[cfg(not(unix))]
    fn effect_scope(&self, _: &str) -> Option<std::convert::Infallible> {
        None
    }

    async fn pump(
        &mut self,
        mut input: ProcessStdin,
        mut out: ProcessStdout,
        deadline: Instant,
    ) -> Result<Vec<u8>, &'static str> {
        for index in 0..=self.max_calls {
            let n = out.read_u32_le().await.map_err(|_| "missing frame")? as usize;
            if n == 0 || n > self.max_bytes + MAX_NAME + 1 {
                return Err("invalid frame size");
            }
            let mut frame = vec![0; n];
            out.read_exact(&mut frame)
                .await
                .map_err(|_| "short frame")?;
            let end = frame.iter().position(|b| *b == 0).ok_or("invalid frame")?;
            let data = &frame[end + 1..];
            if end > MAX_NAME || data.len() > self.max_bytes {
                return Err("frame limit");
            }
            if end == 0 {
                drop(input);
                if self.replay.as_ref().is_some_and(|r| !r.is_finished()) {
                    return Err("unused recorded calls");
                }
                if out.read(&mut [0]).await.map_err(|_| "output error")? != 0 {
                    return Err("trailing data");
                }
                return Ok(data.to_vec());
            }
            if index >= self.max_calls {
                return Err("call limit");
            }
            if self.cancel.is_some_and(RpcCancellation::cancelled) {
                return Err("cancelled");
            }
            if Instant::now() >= deadline {
                return Err("timeout");
            }
            let name = std::str::from_utf8(&frame[..end]).map_err(|_| "invalid name")?;
            if self.policy.is_some_and(|policy| !policy.permits_tool(name)) {
                return Err("tool denied");
            }
            let live;
            let reply = if let Some(cursor) = self.replay.as_mut() {
                let id = cursor
                    .start(TASK, name, data)
                    .map_err(|_| "replay mismatch")?;
                cursor.finish(id).map_err(|_| "incomplete replay")?
            } else {
                let tool = self.tools.get(name);
                // A trusted tool may itself use a synchronous SDK backed by Tokio.
                let call =
                    || async { tokio::task::block_in_place(|| invoke(tool, data, self.max_bytes)) };
                live = match self.effect_scope(name) {
                    #[cfg(unix)]
                    Some(scope) => scope.run(&self.tape, TASK, index, name, data, call).await?,
                    _ => self
                        .tape
                        .external_lookup(TASK, name, data, call)
                        .await
                        .map_err(|_| "recording failed")?,
                };
                live.as_bytes()
            };
            let (tag, bytes) = match reply {
                Reply::Value(v) if v.len() <= self.max_bytes => (b'v', v),
                Reply::Missing => (b'm', &[][..]),
                Reply::Exception(_) => (b'e', &[][..]),
                _ => return Err("invalid replay result"),
            };
            if self.cancel.is_some_and(RpcCancellation::cancelled) {
                return Err("cancelled");
            }
            if Instant::now() >= deadline {
                return Err("timeout");
            }
            let mut encoded = Vec::with_capacity(bytes.len() + 5);
            encoded.extend_from_slice(&(bytes.len() as u32 + 1).to_le_bytes());
            encoded.push(tag);
            encoded.extend_from_slice(bytes);
            input
                .write_all(&encoded)
                .await
                .map_err(|_| "reply pipe closed")?;
        }
        Err("missing result")
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn execute(
    py: Python<'_>,
    runner: &Runner,
    code: String,
    tools: Option<Tools>,
    replay: Option<&[u8]>,
    max_calls: usize,
    cancel: Option<&RpcCancellation>,
    effects: Option<&Bound<'_, PyAny>>,
) -> PyResult<Py<PyDict>> {
    #[cfg(unix)]
    let effects = effects
        .map(|scope| scope.cast::<EffectScope>().map(Bound::get))
        .transpose()
        .map_err(|_| PyValueError::new_err("effects must come from EffectLedger.scope"))?;
    #[cfg(not(unix))]
    if effects.is_some() {
        return Err(pyo3::exceptions::PyNotImplementedError::new_err(
            "side-effect ledgers need a Unix host",
        ));
    }
    if runner
        .policy
        .as_ref()
        .is_some_and(|p| !p.permits_launch("python", true))
    {
        return Err(PyPermissionError::new_err(
            "Python and stdin grants required",
        ));
    }
    if code.len() > MAX_FRAME || code.contains('\0') || max_calls > MAX_CALLS {
        return Err(PyValueError::new_err("invalid source or call limit"));
    }
    if replay.is_some() && tools.is_some() {
        return Err(PyValueError::new_err("replay cannot accept tools"));
    }
    let tools = tools.unwrap_or_default();
    for (name, tool) in &tools {
        if runner
            .policy
            .as_ref()
            .is_some_and(|policy| !policy.permits_tool(name))
        {
            return Err(PyPermissionError::new_err("tool not permitted by manifest"));
        }
        if !valid_tool_name(name) || !tool.bind(py).is_callable() {
            return Err(PyValueError::new_err("invalid tool binding"));
        }
    }
    if cancel.is_some_and(RpcCancellation::cancelled) {
        return Err(PyRuntimeError::new_err("cancelled before launch"));
    }
    let mut channel = Exchange {
        policy: runner.policy.as_ref(),
        cancel,
        tools,
        max_calls,
        max_bytes: runner.output_bytes.min(MAX_FRAME),
        tape: Recorder::new(LIMITS)
            .map_err(|_| PyRuntimeError::new_err("recording unavailable"))?,
        replay: replay
            .map(|raw| CallbackReplay::new(raw, LIMITS))
            .transpose()
            .map_err(|_| PyValueError::new_err("invalid tool recording"))?,
        #[cfg(unix)]
        effects,
    };
    let (result, output) = py.detach(|| {
        runner.host.runtime.block_on(async {
            let mut process = runner
                .sandbox
                .command("python")
                .args(["-I", "-B", "-c", include_str!("guest_rpc.py"), &code])
                .stdin(Stdio::Piped)
                .stdout(Stdio::Piped)
                .stderr(Stdio::Capture)
                .timeout(runner.timeout)
                .spawn()
                .await
                .map_err(failure)?;
            let deadline = Instant::now()
                .checked_add(runner.timeout)
                .ok_or_else(|| PyValueError::new_err("invalid deadline"))?;
            let result = match (process.take_stdin(), process.take_stdout()) {
                (Some(input), Some(out)) => {
                    tokio::select! {
                        biased;
                        () = wait_for_stop(cancel) => Err("cancelled"),
                        result = tokio::time::timeout(runner.timeout, channel.pump(input, out, deadline)) =>
                            result.unwrap_or(Err("timeout")),
                    }
                }
                _ => Err("missing command pipes"),
            };
            if result.is_err() {
                let _ = process.kill();
            }
            let output = process.wait().await.map_err(failure)?;
            Ok::<_, PyErr>((result, output))
        })
    })?;
    let tape = match replay {
        Some(data) => PyBytes::new(py, data),
        None => PyBytes::new(
            py,
            &channel
                .tape
                .export()
                .map_err(|_| PyRuntimeError::new_err("recording failed after call"))?,
        ),
    };
    let reason = if output.reason.as_str() == "timeout" {
        "timeout"
    } else if result == Err("missing frame") && output.status.code() != 0 {
        "guest failed"
    } else if let Err(reason) = &result {
        *reason
    } else if output.status.code() != 0 || output.reason.as_str() != "exited" {
        "guest failed"
    } else {
        "exited"
    };
    let report = PyDict::new(py);
    report.set_item("reason", reason)?;
    report.set_item("code", output.status.code())?;
    report.set_item("tape", tape)?;
    report.set_item("stderr", PyBytes::new(py, output.stderr.bytes()))?;
    report.set_item("stderr_truncated", output.stderr.truncated())?;
    report.set_item(
        "result",
        result
            .ok()
            .filter(|_| reason == "exited")
            .map(|value| PyBytes::new(py, &value)),
    )?;
    Ok(report.unbind())
}
