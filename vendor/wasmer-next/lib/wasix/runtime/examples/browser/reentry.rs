//! A guest the host re-entered through a synchronous call (`Function::call` from a host import,
//! as Edge.js's N-API callbacks do) cannot suspend. On a runtime worker its syscalls block the
//! worker instead, so its waits end, take signals and kills, as anywhere else. The browser
//! counterpart of `tests/reentry.rs`.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use wasix_runtime::{
    Engine, ExecEnv, InstanceAttachment, InstantiationHook, MachineSyscalls, Net, NetConfig,
    ProcessConfig, Stdio, browser,
};
use wasm_bindgen::JsValue;
use wasmer::{
    Function, FunctionEnv, FunctionEnvMut, Imports, Instance, Memory, Module, RuntimeError,
    StoreMut, Value,
};
use wlk_host::{BrowserHost, Host, browser::BrowserExecutor};

/// Provides `custom.reenter(case) -> i32`, a synchronous import that calls the guest's
/// `wait(case)` export and returns what it returned.
struct Reenter;

struct State {
    wait: Option<Function>,
}

struct Attachment(FunctionEnv<State>);

impl InstantiationHook<MachineSyscalls> for Reenter {
    fn provides_import(&self, namespace: &str, name: &str) -> bool {
        namespace == "custom" && name == "reenter"
    }

    fn prepare_imports(
        &self,
        module: &Module,
        store: &mut StoreMut<'_>,
        _: &FunctionEnv<ExecEnv<MachineSyscalls>>,
        imports: &mut Imports,
    ) -> Result<Option<Box<dyn InstanceAttachment>>, RuntimeError> {
        if !module
            .imports()
            .any(|import| self.provides_import(import.module(), import.name()))
        {
            return Ok(None);
        }
        let env = FunctionEnv::new(store, State { wait: None });
        imports.define(
            "custom",
            "reenter",
            Function::new_typed_with_env(
                store,
                &env,
                |mut env: FunctionEnvMut<State>, case: i32| -> Result<i32, RuntimeError> {
                    let wait = env.data().wait.clone().expect("configured");
                    let ret = wait.call(&mut env, &[Value::I32(case)])?;
                    Ok(ret[0].unwrap_i32())
                },
            ),
        );
        Ok(Some(Box::new(Attachment(env))))
    }
}

impl InstanceAttachment for Attachment {
    fn configure(
        &mut self,
        _: &Module,
        store: &mut StoreMut<'_>,
        instance: &Instance,
        _: &Memory,
    ) -> Result<(), RuntimeError> {
        let wait = instance
            .exports
            .get_function("wait")
            .map_err(|error| RuntimeError::new(error.to_string()))?
            .clone();
        self.0.as_mut(store).wait = Some(wait);
        Ok(())
    }

    fn deactivate(&mut self, store: &mut StoreMut<'_>) {
        self.0.as_mut(store).wait = None;
    }
}

const SLEEP: i32 = 0;
const PPOLL: i32 = 2;

/// A guest whose `_start` exits with what `reenter(case)` returns. In `wait`, case `SLEEP`
/// sleeps 10 ms; `PPOLL` writes `ready` to stdout, then waits for a signal.
fn guest(case: i32) -> Result<Vec<u8>, JsValue> {
    wat::parse_str(format!(
        r#"(module
        (import "env" "memory" (memory 1 16 shared))
        (import "wasixv2" "clock_nanosleep_time64" (func $sleep (param i32 i32 i32 i32) (result i32)))
        (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
        (import "wasixv2" "ppoll_time64" (func $ppoll (param i32 i32 i32 i32 i32) (result i32)))
        (import "wasixv2" "exit_group" (func $exit (param i32)))
        (import "custom" "reenter" (func $reenter (param i32) (result i32)))
        ;; A timespec of 10 ms, and the line `ready` prints.
        (data (i32.const 16) "\00\00\00\00\00\00\00\00\80\96\98\00\00\00\00\00")
        (data (i32.const 32) "ready\n")
        (func (export "wait") (param $case i32) (result i32)
          (if (i32.eq (local.get $case) (i32.const {SLEEP}))
            (then (return (call $sleep (i32.const 1) (i32.const 0) (i32.const 16) (i32.const 0)))))
          (drop (call $write (i32.const 1) (i32.const 32) (i32.const 6)))
          (call $ppoll (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 8)))
        (func (export "_start")
          (call $exit (call $reenter (i32.const {case})))))"#
    ))
    .map_err(error)
}

fn error(e: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&e.to_string())
}

/// Runs each case on its own Machine and reports the statuses.
pub(crate) async fn smoke(executor: BrowserExecutor) -> Result<String, JsValue> {
    let host = Arc::new(BrowserHost::new(executor.clone()).map_err(error)?);
    let engine = Engine::default();
    let start = async |case: i32, ready: Arc<AtomicBool>| {
        let machine = Arc::new(
            browser::builder(
                Arc::new(host.services()),
                executor.clone(),
                Net::new(NetConfig::default(), None),
            )
            .instantiation_hook(Arc::new(Reenter))
            .build(),
        );
        let module = wasix_runtime::load(&engine, &guest(case)?).map_err(error)?;
        let stdio = Stdio::from_fns(
            move |out| {
                if out == b"ready\n" {
                    ready.store(true, Ordering::Release);
                }
            },
            |_| {},
        );
        let config = ProcessConfig {
            args: vec!["reentry".into()],
            env: vec![],
            stdio,
        };
        browser::spawn(machine, &executor, engine.clone(), module, config)
            .await
            .map_err(error)
    };
    // Until the guest has printed `ready`, then a little longer, so that it waits.
    let waiting = async |ready: &AtomicBool| -> Result<(), JsValue> {
        for _ in 0..1000 {
            if ready.load(Ordering::Acquire) {
                host.sleep(Duration::from_millis(20)).await;
                return Ok(());
            }
            host.sleep(Duration::from_millis(10)).await;
        }
        Err(error("the re-entered guest never printed `ready`"))
    };

    let slept = start(SLEEP, Arc::default())
        .await?
        .wait()
        .await
        .map_err(error)?;

    let ready = Arc::new(AtomicBool::new(false));
    let run = start(PPOLL, ready.clone()).await?;
    waiting(&ready).await?;
    run.signaller().signal(15).map_err(error)?;
    let terminated = run.wait().await.map_err(error)?;

    let ready = Arc::new(AtomicBool::new(false));
    let run = start(PPOLL, ready.clone()).await?;
    waiting(&ready).await?;
    let killed = run.kill().await.map_err(error)?;

    Ok(serde_json::json!({ "sleep": slept, "sigterm": terminated, "sigkill": killed }).to_string())
}
