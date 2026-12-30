//! Byte-only boundary for an explicitly selected compact language guest.
use super::exception;
use pyo3::{exceptions::PyValueError, prelude::*, types::PyBytes};
use std::time::{Duration, Instant};
use wasmer_world::{Limits, Reactor, ReactorSession};

// Match the 32 MiB memory ceiling in compact/build.py. Initialization and
// each subsequent message have their own deterministic fuel allowance.
const LIMITS: Limits = Limits {
    pages: 512,
    fuel: 50_000_000,
};

#[pyclass(frozen, module = "wasmer_rl._native")]
pub(super) struct Guest(Reactor);

#[pymethods]
impl Guest {
    #[new]
    fn new(module: &Bound<'_, PyBytes>) -> PyResult<Self> {
        let data = module.as_bytes();
        if !data.starts_with(b"\0asm\x01\0\0\0") {
            return Err(PyValueError::new_err("expected a WebAssembly guest"));
        }
        module
            .py()
            .detach(|| Reactor::compile(data, LIMITS))
            .map(Self)
            .map_err(exception)
    }
    fn checkout(&self) -> Channel {
        Channel(self.0.checkout())
    }
}

#[pyclass(module = "wasmer_rl._native")]
pub(super) struct Channel(ReactorSession);

#[pymethods]
impl Channel {
    fn send(
        &mut self,
        request: &Bound<'_, PyBytes>,
        split: usize,
        remaining: f64,
    ) -> PyResult<(Py<PyBytes>, Py<PyBytes>)> {
        let py = request.py();
        let deadline = Duration::try_from_secs_f64(remaining)
            .ok()
            .and_then(|d| Instant::now().checked_add(d))
            .ok_or_else(|| PyValueError::new_err("invalid deadline"))?;
        let payload = request.as_bytes();
        let reply = py
            .detach(|| self.0.call(payload, split, deadline))
            .map_err(exception)?;
        Ok((
            PyBytes::new(py, &reply.output).unbind(),
            PyBytes::new(py, &reply.value).unbind(),
        ))
    }
}
