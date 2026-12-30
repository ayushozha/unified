//! Python bindings for Wasmer World. Guest execution runs without the GIL.

mod commands;
mod frames;
mod multi_agent;
mod reactor;
use commands::{CommandWorld, DEFAULT_OUTPUT_BYTES, DEFAULT_TIMEOUT_MS};
use pyo3::{
    IntoPyObjectExt,
    exceptions::{
        PyBufferError, PyKeyError, PyRuntimeError, PyTimeoutError, PyTypeError, PyValueError,
    },
    ffi,
    prelude::*,
    types::{PyBytes, PyDict, PyString, PyTuple},
};
use std::sync::Arc;
use wasmer_world::{Error, Limits, Type, Value};

fn exception(err: Error) -> PyErr {
    if let Error::Io(e) = err {
        return e.into();
    }
    let message = err.to_string();
    let mut cause = &err;
    while let Error::Batch { source, .. } = cause {
        cause = source;
    }
    match cause {
        Error::Record { .. }
        | Error::Checkpoint(_)
        | Error::Config(_)
        | Error::Module(_)
        | Error::Unsupported(_)
        | Error::ForeignSnapshot => PyValueError::new_err(message),
        Error::Missing(_) => PyKeyError::new_err(message),
        Error::Signature => PyTypeError::new_err(message),
        Error::Exhausted | Error::Timeout => PyTimeoutError::new_err(message),
        _ => PyRuntimeError::new_err(message),
    }
}

fn source_bytes<'a>(source: &'a Bound<'_, PyAny>) -> PyResult<&'a [u8]> {
    if let Ok(text) = source.cast::<PyString>() {
        Ok(text.to_str()?.as_bytes())
    } else {
        Ok(source.cast::<PyBytes>()?.as_bytes())
    }
}

/// Immutable builder. Derived configurations share only the source bytes.
#[pyclass(frozen, module = "wasmer_rl")]
struct WorldBuilder(wasmer_world::WorldBuilder<Arc<[u8]>>);

#[pymethods]
impl WorldBuilder {
    #[new]
    fn new(source: &Bound<'_, PyAny>) -> PyResult<Self> {
        let data: Arc<[u8]> = Arc::from(source_bytes(source)?);
        Ok(Self(wasmer_world::World::builder(data)))
    }

    fn pages(&self, count: u32) -> Self {
        Self(self.0.clone().pages(count))
    }
    fn fuel(&self, points: u64) -> Self {
        Self(self.0.clone().fuel(points))
    }

    fn timeout_ms(&self, milliseconds: u64) -> Self {
        Self(
            self.0
                .clone()
                .timeout(std::time::Duration::from_millis(milliseconds)),
        )
    }

    fn compile(&self, py: Python<'_>) -> PyResult<Program> {
        py.detach(|| self.0.compile())
            .map(Program)
            .map_err(exception)
    }

    fn create(&self, py: Python<'_>) -> PyResult<World> {
        py.detach(|| self.0.create()).map(World).map_err(exception)
    }
}

/// An import-free Wasm program compiled once for many independent worlds.
#[pyclass(frozen, module = "wasmer_rl")]
struct Program(wasmer_world::Program);

#[pymethods]
impl Program {
    #[new]
    #[pyo3(signature = (source, *, pages=None, fuel=None))]
    fn new(source: &Bound<'_, PyAny>, pages: Option<u32>, fuel: Option<u64>) -> PyResult<Self> {
        let data = source_bytes(source)?;
        let defaults = Limits::default();
        let limits = Limits {
            pages: pages.unwrap_or(defaults.pages),
            fuel: fuel.unwrap_or(defaults.fuel),
        };
        source
            .py()
            .detach(|| wasmer_world::Program::compile(data, limits))
            .map(Self)
            .map_err(exception)
    }

    /// Return a JSON comparison summary for the episodes in a local JSONL file.
    #[pyo3(signature = (path, *, expected_runs=None))]
    fn verify_parity(
        &self,
        py: Python<'_>,
        path: std::path::PathBuf,
        expected_runs: Option<usize>,
    ) -> PyResult<String> {
        py.detach(|| {
            let input = std::io::BufReader::new(std::fs::File::open(path)?);
            self.0.verify_parity(input, expected_runs)?.json()
        })
        .map_err(exception)
    }

    /// Verify a concatenation of WPR1 episodes directly from immutable bytes.
    #[pyo3(signature = (data, *, expected_runs=None))]
    fn verify_parity_frames(
        &self,
        data: &Bound<'_, PyBytes>,
        expected_runs: Option<usize>,
    ) -> PyResult<String> {
        let frames = data.as_bytes();
        data.py()
            .detach(|| self.0.verify_parity_frames(frames, expected_runs)?.json())
            .map_err(exception)
    }

    fn create(&self) -> World {
        World(self.0.create())
    }
}

/// An immutable checkpoint. memoryview(snapshot) keeps its backing alive.
#[pyclass(frozen, module = "wasmer_rl")]
struct Snapshot(wasmer_world::Snapshot);

#[pymethods]
impl Snapshot {
    unsafe fn __getbuffer__(
        slf: Bound<'_, Self>,
        view: *mut ffi::Py_buffer,
        flags: std::ffi::c_int,
    ) -> PyResult<()> {
        if view.is_null() {
            return Err(PyBufferError::new_err("missing Py_buffer"));
        }
        let data = slf.get().0.memory();
        let length =
            isize::try_from(data.len()).map_err(|_| PyBufferError::new_err("memory too large"))?;
        // SAFETY: CPython owns the supplied view. FillInfo takes a reference to this
        // frozen exporter and rejects writable requests. Its immutable Rust image
        // holds the entire slice until CPython releases the last exported view.
        let rc = unsafe {
            ffi::PyBuffer_FillInfo(
                view,
                slf.as_ptr(),
                data.as_ptr().cast_mut().cast(),
                length,
                1,
                flags,
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(PyErr::fetch(slf.py()))
        }
    }
}

fn argument(ty: Type, obj: Bound<'_, PyAny>) -> PyResult<Value> {
    Ok(match ty {
        Type::I32 => Value::I32(obj.extract()?),
        Type::I64 => Value::I64(obj.extract()?),
        Type::F32 => Value::F32(obj.extract()?),
        Type::F64 => Value::F64(obj.extract()?),
        Type::V128 => Value::V128(obj.extract()?),
        _ => return Err(exception(Error::Signature)),
    })
}

fn result(py: Python<'_>, value: Value) -> PyResult<Py<PyAny>> {
    match value {
        Value::I32(n) => n.into_py_any(py),
        Value::I64(n) => n.into_py_any(py),
        Value::F32(n) => n.into_py_any(py),
        Value::F64(n) => n.into_py_any(py),
        Value::V128(n) => n.into_py_any(py),
        _ => Err(exception(Error::Signature)),
    }
}

/// Cumulative host accounting. All attached branches share one balance.
#[pyclass(frozen, module = "wasmer_rl")]
struct AgentBudget(wasmer_world::AgentBudget);

#[pymethods]
impl AgentBudget {
    #[new]
    #[pyo3(signature = (*, fuel, calls))]
    fn new(fuel: u64, calls: u64) -> Self {
        Self(wasmer_world::AgentBudget::new(fuel, calls))
    }

    #[getter]
    fn remaining(&self, py: Python<'_>) -> PyResult<(u64, u64)> {
        py.detach(|| self.0.remaining()).map_err(exception)
    }
}

/// A live branch. Forking shares an immutable image until the next successful call.
#[pyclass(module = "wasmer_rl")]
struct World(wasmer_world::World);

#[pymethods]
impl World {
    #[staticmethod]
    fn builder(source: &Bound<'_, PyAny>) -> PyResult<WorldBuilder> {
        WorldBuilder::new(source)
    }

    #[staticmethod]
    #[pyo3(signature = (source, *, pages=None, fuel=None))]
    fn create(source: &Bound<'_, PyAny>, pages: Option<u32>, fuel: Option<u64>) -> PyResult<Self> {
        Ok(Program::new(source, pages, fuel)?.create())
    }

    /// Start an offline command environment from local WebC package bytes.
    #[staticmethod]
    #[pyo3(signature = (packages, *, timeout_ms=DEFAULT_TIMEOUT_MS, output_bytes=DEFAULT_OUTPUT_BYTES, dependencies=None, manifest=None))]
    fn sandbox(
        py: Python<'_>,
        packages: Vec<Vec<u8>>,
        timeout_ms: u64,
        output_bytes: usize,
        dependencies: Option<commands::Dependencies>,
        manifest: Option<&str>,
    ) -> PyResult<CommandWorld> {
        CommandWorld::open(
            py,
            packages,
            timeout_ms,
            output_bytes,
            dependencies,
            manifest,
        )
    }

    /// Execute a typed numeric export.
    #[pyo3(signature = (name, *args))]
    fn exec(&mut self, name: &str, args: &Bound<'_, PyTuple>) -> PyResult<Py<PyAny>> {
        self.call(name, args)
    }

    #[pyo3(signature = (name, *args))]
    fn call(&mut self, name: &str, args: &Bound<'_, PyTuple>) -> PyResult<Py<PyAny>> {
        let py = args.py();
        let params = self.0.parameters(name).map_err(exception)?;
        if params.len() != args.len() {
            return Err(exception(Error::Signature));
        }
        let values = params
            .into_iter()
            .zip(args.iter())
            .map(|(ty, obj)| argument(ty, obj))
            .collect::<PyResult<Vec<_>>>()?;
        let output = py
            .detach(|| self.0.call(name, &values))
            .map_err(exception)?;
        match output.len() {
            0 => Ok(py.None()),
            1 => result(py, output[0].clone()),
            _ => {
                let items = output
                    .into_vec()
                    .into_iter()
                    .map(|v| result(py, v))
                    .collect::<PyResult<Vec<_>>>()?;
                Ok(PyTuple::new(py, items)?.into_any().unbind())
            }
        }
    }

    fn attach_budget(&mut self, budget: &AgentBudget) -> PyResult<()> {
        self.0.attach_budget(budget.0.clone()).map_err(exception)
    }

    /// Atomically publish a local checkpoint, replacing any existing file.
    fn save(&self, py: Python<'_>, path: std::path::PathBuf) -> PyResult<()> {
        py.detach(|| self.0.save(path)).map_err(exception)
    }

    /// Restore a trusted local checkpoint for this exact source and configuration.
    fn restore(&mut self, py: Python<'_>, path: std::path::PathBuf) -> PyResult<()> {
        py.detach(|| self.0.restore(path)).map_err(exception)
    }

    /// Compare this world to a snapshot from the same program, including private globals.
    fn diff(&self, py: Python<'_>, before: &Snapshot) -> PyResult<Py<PyAny>> {
        let delta = py.detach(|| self.0.diff(&before.0)).map_err(exception)?;
        let value = py
            .import("json")?
            .call_method1("loads", (delta.state.to_json_pretty(),))?;
        value.set_item("identical", delta.is_identical())?;
        value.set_item("episode_before", delta.episode_before)?;
        value.set_item("episode_after", delta.episode_after)?;
        Ok(value.unbind())
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot(self.0.snapshot())
    }
    fn fork(&self) -> Self {
        Self(self.0.fork())
    }
    fn rewind(&mut self, snapshot: &Snapshot) -> PyResult<()> {
        self.0.rewind(&snapshot.0).map_err(exception)
    }
    /// Return (observation, reward, terminated, truncated, info).
    fn step(&mut self, py: Python<'_>, action: i32) -> PyResult<Py<PyAny>> {
        let step = py.detach(|| self.0.step(action)).map_err(exception)?;
        transition(py, step)
    }

    /// Reset an episode or rewind a plain module to its original image.
    #[pyo3(signature = (*, seed=None))]
    fn reset(&mut self, py: Python<'_>, seed: Option<u64>) -> PyResult<Py<PyAny>> {
        if seed.is_none() && self.0.parameters("reset").is_err() {
            self.0.reset();
            return Ok(py.None());
        }
        let obs = py
            .detach(|| self.0.reset_episode(seed.unwrap_or_default()))
            .map_err(exception)?;
        (obs, PyDict::new(py)).into_py_any(py)
    }

    #[getter]
    fn pages(&self) -> u32 {
        self.0.pages()
    }
}

#[pymodule]
fn _native(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<CommandWorld>()?;
    module.add_class::<multi_agent::AgentWorlds>()?;
    module.add_class::<commands::RpcCancellation>()?;
    module.add_class::<commands::SessionHost>()?;
    #[cfg(unix)]
    module.add_class::<commands::EffectLedger>()?;
    #[cfg(unix)]
    module.add_class::<commands::EffectScope>()?;
    module.add_class::<AgentBudget>()?;
    module.add_class::<WorldBuilder>()?;
    module.add_class::<Program>()?;
    module.add_class::<reactor::Guest>()?;
    module.add_class::<reactor::Channel>()?;
    module.add_class::<World>()?;
    module.add_class::<Pool>()?;
    module.add_class::<Snapshot>()?;
    module.add_function(wrap_pyfunction!(frames::describe_frame, module)?)?;
    module.add_function(wrap_pyfunction!(frames::pool_snapshots, module)?)
}

fn transition(py: Python<'_>, step: wasmer_world::Step) -> PyResult<Py<PyAny>> {
    let info = PyDict::new(py);
    info.set_item("step", step.number)?;
    (
        step.observation,
        step.reward,
        step.terminated,
        step.truncated,
        info,
    )
        .into_py_any(py)
}

/// A fixed pool of branches. Each batch commits in full or leaves every lane unchanged.
#[pyclass(module = "wasmer_rl")]
struct Pool(wasmer_world::Pool);

#[pymethods]
impl Pool {
    #[new]
    #[pyo3(signature = (world, size, *, workers=None))]
    fn new(py: Python<'_>, world: &World, size: usize, workers: Option<usize>) -> PyResult<Self> {
        py.detach(|| wasmer_world::Pool::new(&world.0, size, workers))
            .map(Self)
            .map_err(exception)
    }

    fn __len__(&self) -> usize {
        self.0.size()
    }

    #[getter]
    fn workers(&self) -> usize {
        self.0.workers()
    }

    /// Run one action per lane and return step tuples in input order.
    fn step_batch(&mut self, py: Python<'_>, actions: Vec<i32>) -> PyResult<Vec<Py<PyAny>>> {
        py.detach(|| self.0.step_batch(&actions))
            .map_err(exception)?
            .into_iter()
            .map(|s| transition(py, s))
            .collect()
    }

    /// Reset each seeded lane. None skips that lane and returns None in its place.
    fn reset_batch(&mut self, py: Python<'_>, seeds: Vec<Option<u64>>) -> PyResult<Vec<Py<PyAny>>> {
        py.detach(|| self.0.reset_batch(&seeds))
            .map_err(exception)?
            .into_iter()
            .map(|obs| match obs {
                Some(value) => (value, PyDict::new(py)).into_py_any(py),
                None => Ok(py.None()),
            })
            .collect()
    }
}
