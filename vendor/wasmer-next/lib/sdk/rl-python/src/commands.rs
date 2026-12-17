#[cfg(unix)]
mod effects;
mod rpc;
#[cfg(unix)]
pub(super) use effects::{EffectLedger, EffectScope};
pub(super) use rpc::RpcCancellation;

use pyo3::{
    exceptions::{PyPermissionError, PyRuntimeError, PyValueError},
    prelude::*,
    types::{PyBytes, PyDict},
};
use std::time::Duration;
use tempfile::TempDir;
use tokio::runtime::{Builder, Runtime};
use wasmer_sdk::{NetworkPolicy, PackageSource, Sandbox, Wasmer, WasmerConfig};
use wlk_policy::{Capabilities, Network};

pub(super) const DEFAULT_TIMEOUT_MS: u64 = 30_000;
pub(super) const DEFAULT_OUTPUT_BYTES: usize = 1 << 20;

fn failure(error: wasmer_sdk::Error) -> PyErr {
    PyRuntimeError::new_err(error.to_string())
}

pub(super) type Dependencies = std::collections::BTreeMap<String, Vec<u8>>;

fn index_dependencies(root: &std::path::Path, packages: &Dependencies) -> PyResult<()> {
    for (id, bytes) in packages {
        let invalid = || PyValueError::new_err("expected namespace/package@version");
        let (name, version) = id.split_once('@').ok_or_else(invalid)?;
        let (namespace, package) = name.split_once('/').ok_or_else(invalid)?;
        for item in [namespace, package] {
            if item.is_empty()
                || matches!(item, "." | "..")
                || !item
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
            {
                return Err(invalid());
            }
        }
        let version = version.parse::<semver::Version>().map_err(|_| invalid())?;
        let directory = root.join(namespace).join(package);
        std::fs::create_dir_all(&directory)?;
        let mut file = std::fs::File::create_new(directory.join(format!("{version}.webc")))?;
        std::io::Write::write_all(&mut file, bytes)?;
    }
    Ok(())
}

struct Runner {
    runtime: Runtime,
    client: Wasmer,
    sandbox: Sandbox,
    timeout: Duration,
    output_bytes: usize,
    _cache: TempDir,
    policy: Option<Capabilities>,
}

impl Runner {
    fn new(
        packages: Vec<Vec<u8>>,
        timeout_ms: u64,
        output_bytes: usize,
        dependencies: Dependencies,
        policy: Option<Capabilities>,
    ) -> PyResult<Self> {
        if packages.is_empty() || timeout_ms == 0 {
            return Err(PyValueError::new_err(
                "supply a local package and a positive deadline",
            ));
        }
        if let Some(permissions) = &policy
            && packages
                .iter()
                .chain(dependencies.values())
                .any(|p| !permissions.permits_package(p))
        {
            return Err(PyPermissionError::new_err(
                "package not permitted by manifest",
            ));
        }
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        let cache = tempfile::tempdir()?;
        let mut config = WasmerConfig::default();
        config.registry.offline = true;
        config.cache.root = cache.path().to_path_buf();
        config.output_bytes = output_bytes;
        // Some WebCs have hash-only identities. The local registry uses
        // namespace/package/version.webc for their named dependency requests.
        if !dependencies.is_empty() {
            let root = cache.path().join("registry");
            index_dependencies(&root, &dependencies)?;
            config.registry.local_packages.push(root);
        }
        let client = Wasmer::with_config(config).map_err(failure)?;
        let network = match policy.as_ref().map(|p| p.network) {
            Some(Network::Loopback) => wasmer_sdk::net::Network::offline(),
            _ => NetworkPolicy::Disabled.into(),
        };
        let mut builder = client
            .sandboxes()
            .create()
            .workspace(policy.as_ref().is_none_or(|p| p.workspace))
            .network(network);
        for data in packages {
            builder = builder.package(PackageSource::webc(data));
        }
        let sandbox = match runtime.block_on(builder.into_future()) {
            Ok(sandbox) => sandbox,
            Err(error) => {
                let _ = runtime.block_on(client.shutdown());
                return Err(failure(error));
            }
        };
        Ok(Self {
            runtime,
            client,
            sandbox,
            timeout: Duration::from_millis(timeout_ms),
            output_bytes,
            _cache: cache,
            policy,
        })
    }
}

/// Local WASIX processes with no host mounts or external network.
#[pyclass(module = "wasmer_rl")]
pub(super) struct CommandWorld(Option<Runner>);

impl CommandWorld {
    pub(super) fn open(
        py: Python<'_>,
        packages: Vec<Vec<u8>>,
        timeout_ms: u64,
        output_bytes: usize,
        dependencies: Option<Dependencies>,
        manifest: Option<&str>,
    ) -> PyResult<Self> {
        let policy = manifest
            .map(Capabilities::from_json)
            .transpose()
            .map_err(PyValueError::new_err)?;
        py.detach(move || {
            Runner::new(
                packages,
                timeout_ms,
                output_bytes,
                dependencies.unwrap_or_default(),
                policy,
            )
        })
        .map(|runner| Self(Some(runner)))
    }

    fn shutdown(&mut self) -> PyResult<()> {
        if let Some(runner) = self.0.take() {
            runner
                .runtime
                .block_on(runner.client.shutdown())
                .map_err(failure)?;
        }
        Ok(())
    }
}

impl Drop for CommandWorld {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

#[pymethods]
impl CommandWorld {
    /// Execute a guest program with literal arguments. No host shell is involved.
    #[pyo3(signature = (command, *args, stdin=None, timeout_ms=None))]
    fn exec(
        &self,
        py: Python<'_>,
        command: String,
        args: Vec<String>,
        stdin: Option<Vec<u8>>,
        timeout_ms: Option<u64>,
    ) -> PyResult<Py<PyDict>> {
        let runner = self
            .0
            .as_ref()
            .ok_or_else(|| PyRuntimeError::new_err("sandbox is closed"))?;
        if runner
            .policy
            .as_ref()
            .is_some_and(|p| !p.permits_launch(&command, stdin.is_some()))
        {
            return Err(PyPermissionError::new_err(
                "command or stdin not permitted by manifest",
            ));
        }
        let timeout = timeout_ms
            .map(Duration::from_millis)
            .unwrap_or(runner.timeout);
        if timeout.is_zero() || timeout > runner.timeout {
            return Err(PyValueError::new_err(
                "deadline must be positive and within the sandbox limit",
            ));
        }
        let output = py
            .detach(move || {
                let mut cmd = runner.sandbox.command(command);
                cmd.args(args)
                    .input(stdin.unwrap_or_default())
                    .timeout(timeout);
                runner.runtime.block_on(cmd.output())
            })
            .map_err(failure)?;
        let result = PyDict::new(py);
        result.set_item("code", output.status.code())?;
        result.set_item("reason", output.reason.as_str())?;
        result.set_item("stdout", PyBytes::new(py, output.stdout.bytes()))?;
        result.set_item("stderr", PyBytes::new(py, output.stderr.bytes()))?;
        result.set_item("stdout_truncated", output.stdout.truncated())?;
        result.set_item("stderr_truncated", output.stderr.truncated())?;
        Ok(result.unbind())
    }

    /// Run guest Python with named byte callbacks or replay a trusted recording.
    /// Report the result and tape even when guest code fails after a host call.
    /// `effects` (from `EffectLedger.scope`) records the named irreversible tools
    /// before they run and refuses to repeat one after a rewind or restart.
    #[allow(clippy::too_many_arguments)]
    #[pyo3(signature = (code, *, tools=None, replay=None, max_calls=32, cancel=None, effects=None))]
    fn exec_rpc(
        &self,
        py: Python<'_>,
        code: String,
        tools: Option<std::collections::BTreeMap<String, Py<PyAny>>>,
        replay: Option<&[u8]>,
        max_calls: usize,
        cancel: Option<&RpcCancellation>,
        effects: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Py<PyDict>> {
        let runner = self
            .0
            .as_ref()
            .ok_or_else(|| PyRuntimeError::new_err("sandbox is closed"))?;
        rpc::execute(py, runner, code, tools, replay, max_calls, cancel, effects)
    }

    /// Run Python source through the supplied guest Python package.
    #[pyo3(signature = (code, *, stdin=None, timeout_ms=None))]
    fn exec_code(
        &self,
        py: Python<'_>,
        code: String,
        stdin: Option<Vec<u8>>,
        timeout_ms: Option<u64>,
    ) -> PyResult<Py<PyDict>> {
        self.exec(
            py,
            "python".into(),
            vec!["-c".into(), code],
            stdin,
            timeout_ms,
        )
    }

    fn close(&mut self, py: Python<'_>) -> PyResult<()> {
        py.detach(|| self.shutdown())
    }

    fn __enter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn __exit__(
        &mut self,
        py: Python<'_>,
        _ty: &Bound<'_, PyAny>,
        _value: &Bound<'_, PyAny>,
        _tb: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        self.close(py)
    }
}
