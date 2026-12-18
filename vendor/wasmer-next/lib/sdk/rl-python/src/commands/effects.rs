//! Opt-in ledger for host tools whose effects cannot be rewound (AGT-17).
//! A tool named in a scope is recorded before it runs; a live re-run of the
//! same agent, branch and turn is refused instead of repeating the effect.
use pyo3::{
    exceptions::{PyRuntimeError, PyValueError},
    prelude::*,
    types::{PyBytes, PyDict},
};
use std::{collections::BTreeSet, path::PathBuf, sync::Arc};
use wlk_policy::valid_tool_name;
use wlk_record::ledger::{
    EffectError, LedgerError, MAX_NAME, Origin, SideEffectLedger, SyncPolicy, verify_file,
};
use wlk_record::{Recorder, Reply};
use wlk_syscalls::TaskId;

fn policy(durability: &str) -> PyResult<SyncPolicy> {
    match durability {
        "full" => Ok(SyncPolicy::Full),
        "os" => Ok(SyncPolicy::Os),
        _ => Err(PyValueError::new_err("durability must be 'full' or 'os'")),
    }
}

fn secret(key: Option<&[u8]>) -> PyResult<Option<[u8; 32]>> {
    key.map(|k| {
        k.try_into()
            .map_err(|_| PyValueError::new_err("key must be 32 bytes"))
    })
    .transpose()
}

fn ledger_error(error: LedgerError) -> PyErr {
    PyRuntimeError::new_err(format!("side-effect ledger: {error:?}"))
}

fn name(value: &str) -> PyResult<String> {
    if value.is_empty() || value.len() > MAX_NAME {
        return Err(PyValueError::new_err("invalid agent or branch name"));
    }
    Ok(value.into())
}

/// A durable, hash-chained record of one agent's irreversible host calls.
/// One process may hold a ledger file at a time.
#[pyclass(module = "wasmer_rl", frozen)]
pub(crate) struct EffectLedger {
    ledger: Arc<SideEffectLedger>,
    agent: String,
}

#[pymethods]
impl EffectLedger {
    #[new]
    #[pyo3(signature = (path, *, agent, key=None, durability="full"))]
    fn new(
        py: Python<'_>,
        path: PathBuf,
        agent: &str,
        key: Option<&[u8]>,
        durability: &str,
    ) -> PyResult<Self> {
        let (agent, policy, key) = (name(agent)?, policy(durability)?, secret(key)?);
        let (ledger, _) = py
            .detach(|| SideEffectLedger::open(&path, policy, key.as_ref()))
            .map_err(ledger_error)?;
        Ok(Self {
            ledger: Arc::new(ledger),
            agent,
        })
    }

    /// Calls for `exec_rpc(effects=...)`. Call `i` of a run uses turn
    /// `first_turn + i`, matching `wasmer_rl.cassette` numbering.
    #[pyo3(signature = (*, branch, first_turn, irreversible))]
    fn scope(
        &self,
        branch: &str,
        first_turn: u64,
        irreversible: BTreeSet<String>,
    ) -> PyResult<EffectScope> {
        if irreversible.is_empty() || !irreversible.iter().all(|t| valid_tool_name(t)) {
            return Err(PyValueError::new_err("name at least one valid tool"));
        }
        Ok(EffectScope {
            ledger: self.ledger.clone(),
            agent: self.agent.clone(),
            branch: name(branch)?,
            first_turn,
            irreversible,
        })
    }

    /// Durable entries, intents and outcomes together.
    #[getter]
    fn size(&self) -> PyResult<u64> {
        Ok(self.ledger.head().map_err(ledger_error)?.size)
    }

    /// Sequence numbers of intents whose outcome was never recorded.
    fn in_doubt(&self) -> PyResult<Vec<u64>> {
        self.ledger.in_doubt().map_err(ledger_error)
    }

    /// Make deferred outcomes durable now.
    fn flush(&self, py: Python<'_>) -> PyResult<()> {
        py.detach(|| self.ledger.flush()).map_err(ledger_error)
    }

    /// Read-only audit of a ledger file: size, Merkle root and torn bytes.
    #[staticmethod]
    #[pyo3(signature = (path, *, key=None))]
    fn verify(py: Python<'_>, path: PathBuf, key: Option<&[u8]>) -> PyResult<Py<PyDict>> {
        let key = secret(key)?;
        let audit = py
            .detach(|| verify_file(&path, key.as_ref()))
            .map_err(ledger_error)?;
        let report = PyDict::new(py);
        report.set_item("size", audit.head.size)?;
        report.set_item("root", PyBytes::new(py, &audit.head.root))?;
        report.set_item("torn_bytes", audit.torn_bytes)?;
        Ok(report.unbind())
    }
}

/// Which tools of one `exec_rpc` run are irreversible, and where they run.
#[pyclass(module = "wasmer_rl", frozen)]
pub(crate) struct EffectScope {
    ledger: Arc<SideEffectLedger>,
    agent: String,
    branch: String,
    first_turn: u64,
    irreversible: BTreeSet<String>,
}

impl EffectScope {
    pub(super) fn covers(&self, tool: &str) -> bool {
        self.irreversible.contains(tool)
    }

    /// Record, then run the call. A key already in the ledger is refused
    /// without calling the tool.
    pub(super) async fn run<F: Future<Output = Reply<Vec<u8>>>>(
        &self,
        tape: &Recorder,
        task: TaskId,
        index: usize,
        tool: &str,
        request: &[u8],
        invoke: impl FnOnce() -> F,
    ) -> Result<Reply<Vec<u8>>, &'static str> {
        let turn = u64::try_from(index)
            .ok()
            .and_then(|i| self.first_turn.checked_add(i))
            .ok_or("turn overflow")?;
        let origin = Origin {
            agent: &self.agent,
            branch: &self.branch,
            turn,
        };
        tape.external_effect(&self.ledger, origin, task, tool, request, invoke)
            .await
            .map_err(|error| match error {
                EffectError::AlreadyRecorded { .. } => "effect already recorded",
                EffectError::BeforeCall(_)
                | EffectError::AfterCall {
                    recorded: false, ..
                } => "ledger unavailable",
                EffectError::Refused { .. } | EffectError::AfterCall { .. } => "recording failed",
            })
    }
}
