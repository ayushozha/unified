//! Python bindings for Wasmer World. Guest execution runs without the GIL.

use pyo3::{
    IntoPyObjectExt,
    exceptions::{
        PyBufferError, PyKeyError, PyRuntimeError, PyTimeoutError, PyTypeError, PyValueError,
    },
    ffi,
    prelude::*,
    types::{PyBytes, PyString, PyTuple},
};
use wasmer_world::{Error, Limits, Type, Value};

fn exception(err: Error) -> PyErr {
    let message = err.to_string();
    match err {
        Error::Config(_) | Error::Module(_) | Error::Unsupported(_) | Error::ForeignSnapshot => {
            PyValueError::new_err(message)
        }
        Error::Missing(_) => PyKeyError::new_err(message),
        Error::Signature => PyTypeError::new_err(message),
        Error::Exhausted => PyTimeoutError::new_err(message),
        _ => PyRuntimeError::new_err(message),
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
        let data = if let Ok(text) = source.cast::<PyString>() {
            text.to_str()?.as_bytes()
        } else {
            source.cast::<PyBytes>()?.as_bytes()
        };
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

/// A live branch. Forking shares an immutable image until the next successful call.
#[pyclass(module = "wasmer_rl")]
struct World(wasmer_world::World);

#[pymethods]
impl World {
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

    fn snapshot(&self) -> Snapshot {
        Snapshot(self.0.snapshot())
    }
    fn fork(&self) -> Self {
        Self(self.0.fork())
    }
    fn rewind(&mut self, snapshot: &Snapshot) -> PyResult<()> {
        self.0.rewind(&snapshot.0).map_err(exception)
    }
    fn reset(&mut self) {
        self.0.reset()
    }
    #[getter]
    fn pages(&self) -> u32 {
        self.0.pages()
    }
}

#[pymodule]
fn _native(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<Program>()?;
    module.add_class::<World>()?;
    module.add_class::<Snapshot>()
}
