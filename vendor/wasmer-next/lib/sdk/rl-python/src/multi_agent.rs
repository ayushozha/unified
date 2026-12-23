//! The native half of `wasmer_rl.multi_agent`. Observations and actions cross as JSON.
use pyo3::{
    exceptions::{PyRuntimeError, PyValueError},
    prelude::*,
};
use std::time::Duration;
use tempfile::TempDir;
use tokio::runtime::{Builder, Runtime};
use wasmer_multi_agent::{Config, Environment, Error, Grant, Transport, World};
use wasmer_sdk::{PackageSource, Wasmer, WasmerConfig};

fn failure(error: Error) -> PyErr {
    let message = error.to_string();
    match error {
        Error::Config(_) | Error::Step(_) => PyValueError::new_err(message),
        _ => PyRuntimeError::new_err(message),
    }
}

fn invalid(error: serde_json::Error) -> PyErr {
    PyValueError::new_err(error.to_string())
}

struct Running {
    env: Environment,
    client: Wasmer,
    runtime: Runtime,
    _cache: TempDir,
}

#[pyclass(module = "wasmer_rl")]
pub(super) struct AgentWorlds(Option<Running>);

impl AgentWorlds {
    fn running(&mut self) -> PyResult<&mut Running> {
        self.0
            .as_mut()
            .ok_or_else(|| PyRuntimeError::new_err("the environment is closed"))
    }

    fn shutdown(&mut self) -> PyResult<()> {
        let Some(running) = self.0.take() else {
            return Ok(());
        };
        let Running {
            env,
            client,
            runtime,
            _cache,
        } = running;
        runtime
            .block_on(async {
                let closed = env.close().await;
                client.shutdown().await.map_err(Error::from)?;
                closed
            })
            .map_err(failure)
    }
}

impl Drop for AgentWorlds {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

#[pymethods]
impl AgentWorlds {
    /// `agents` are `(name, source)`; `grants` are `(from, to, port, "tcp" or "udp")`.
    #[new]
    fn new(
        py: Python<'_>,
        package: Vec<u8>,
        referee: String,
        agents: Vec<(String, String)>,
        grants: Vec<(String, String, u16, String)>,
        step_timeout: Duration,
        start_timeout: Duration,
    ) -> PyResult<Self> {
        let grants = grants
            .into_iter()
            .map(|(from, to, port, transport)| {
                let transport = match transport.as_str() {
                    "tcp" => Transport::Tcp,
                    "udp" => Transport::Udp,
                    _ => return Err(PyValueError::new_err("expected `tcp` or `udp`")),
                };
                Ok(Grant {
                    from,
                    to,
                    port,
                    transport,
                })
            })
            .collect::<PyResult<_>>()?;
        py.detach(move || {
            let runtime = Builder::new_multi_thread().enable_all().build()?;
            let cache = tempfile::tempdir()?;
            let mut config = WasmerConfig::default();
            config.registry.offline = true;
            config.cache.root = cache.path().to_path_buf();
            let client = Wasmer::with_config(config).map_err(|e| failure(e.into()))?;
            let env = runtime.block_on(async {
                let package = client.packages().load(PackageSource::webc(package)).await?;
                let world = |source| World::python(package.clone(), source);
                let config = Config {
                    referee: world(referee),
                    agents: agents.into_iter().map(|(n, s)| (n, world(s))).collect(),
                    grants,
                    step_timeout,
                    start_timeout,
                };
                Environment::new(&client, config).await
            });
            match env {
                Ok(env) => Ok(Self(Some(Running {
                    env,
                    client,
                    runtime,
                    _cache: cache,
                }))),
                Err(error) => {
                    let _ = runtime.block_on(client.shutdown());
                    Err(failure(error))
                }
            }
        })
    }

    /// The first observations, as a JSON object by agent.
    fn reset(&mut self, py: Python<'_>, seed: Option<u64>) -> PyResult<String> {
        let Running { env, runtime, .. } = self.running()?;
        let observations = py
            .detach(|| runtime.block_on(env.reset(seed)))
            .map_err(failure)?;
        serde_json::to_string(&observations).map_err(invalid)
    }

    /// Takes a JSON object of actions by agent and returns the step as JSON.
    fn step(&mut self, py: Python<'_>, actions: &str) -> PyResult<String> {
        let Running { env, runtime, .. } = self.running()?;
        let actions = serde_json::from_str(actions).map_err(invalid)?;
        let step = py
            .detach(|| runtime.block_on(env.step(actions)))
            .map_err(failure)?;
        serde_json::to_string(&step).map_err(invalid)
    }

    fn close(&mut self, py: Python<'_>) -> PyResult<()> {
        py.detach(|| self.shutdown())
    }
}
