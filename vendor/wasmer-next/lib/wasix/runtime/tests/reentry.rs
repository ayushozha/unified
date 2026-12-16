//! A guest the host re-entered through a synchronous call (`Function::call` from a host import,
//! as an embedder's callback or a JavaScript engine does) cannot suspend. Its syscalls block
//! its host thread instead, so its waits end, take signals and kills, as anywhere else.
#![cfg(all(feature = "sys", feature = "tokio", not(target_arch = "wasm32")))]

use std::{
    io::Write,
    sync::{Arc, Mutex},
    time::Duration,
};

use wasix_runtime::{
    BlockingSource, ExecEnv, InstanceAttachment, InstantiationHook, Machine, MachineSyscalls,
    ProcessConfig, Stdio,
};
use wasmer::{
    Function, FunctionEnv, FunctionEnvMut, Imports, Instance, Memory, Module, RuntimeError,
    StoreMut, Value,
};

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
const READ: i32 = 1;
const PPOLL: i32 = 2;
const FUTEX: i32 = 3;
const EPOLL: i32 = 4;
const INTERRUPT: i32 = 5;
const RESTART: i32 = 6;

/// A guest whose `_start` exits with what `reenter(case)` returns.
fn guest(case: i32) -> Vec<u8> {
    wat::parse_str(format!(
        r#"(module
        (import "env" "memory" (memory 1 16 shared))
        (import "wasixv2" "clock_nanosleep_time64" (func $sleep (param i32 i32 i32 i32) (result i32)))
        (import "wasixv2" "read" (func $read (param i32 i32 i32) (result i32)))
        (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
        (import "wasixv2" "ppoll_time64" (func $ppoll (param i32 i32 i32 i32 i32) (result i32)))
        (import "wasixv2" "futex_time64" (func $futex (param i32 i32 i32 i32 i32 i32) (result i32)))
        (import "wasixv2" "epoll_create1" (func $create (param i32) (result i32)))
        (import "wasixv2" "epoll_pwait" (func $epoll (param i32 i32 i32 i32 i32 i32) (result i32)))
        (import "wasixv2" "exit_group" (func $exit (param i32)))
        (import "wasixv2" "signal_callback_register" (func $register (param i32 i32) (result i32)))
        (import "wasixv2" "rt_sigaction" (func $sigaction (param i32 i32 i32 i32) (result i32)))
        (import "custom" "reenter" (func $reenter (param i32) (result i32)))
        (global (export "__stack_pointer") (mut i32) (i32.const 0x8000))
        (table (export "__indirect_function_table") 3 funcref)
        (elem (i32.const 1) $trampoline $handler)
        (func $trampoline (param i32 i32 i32)
          (i32.store (i32.const 96) (i32.const 1)))
        (func $handler (param i32))
        ;; A timespec of 10 ms, and the line `ready` prints.
        (data (i32.const 16) "\00\00\00\00\00\00\00\00\80\96\98\00\00\00\00\00")
        (data (i32.const 32) "ready\n")
        (func (export "wait") (param $case i32) (result i32)
          (if (i32.eq (local.get $case) (i32.const {SLEEP}))
            (then (return (call $sleep (i32.const 1) (i32.const 0) (i32.const 16) (i32.const 0)))))
          (if (i32.eq (local.get $case) (i32.const {FUTEX}))
            (then (return (i32.ne (i32.const -110) (call $futex (i32.const 64) (i32.const 128)
              (i32.const 0) (i32.const 16) (i32.const 0) (i32.const 0))))))
          (if (i32.eq (local.get $case) (i32.const {EPOLL}))
            (then (return (call $epoll (call $create (i32.const 0)) (i32.const 64)
              (i32.const 1) (i32.const 10) (i32.const 0) (i32.const 8)))))
          (if (i32.ge_s (local.get $case) (i32.const {INTERRUPT}))
            (then
              (drop (call $register (i32.const 1) (i32.const 0)))
              (i32.store (i32.const 128) (i32.const 2))
              (if (i32.eq (local.get $case) (i32.const {RESTART}))
                (then (i32.store (i32.const 132) (i32.const 0x10000000))))
              (drop (call $sigaction (i32.const 10) (i32.const 128) (i32.const 0) (i32.const 8)))))
          (drop (call $write (i32.const 1) (i32.const 32) (i32.const 6)))
          (if (i32.ge_s (local.get $case) (i32.const {INTERRUPT}))
            (then
              (return (i32.add (call $read (i32.const 0) (i32.const 64) (i32.const 1))
                               (i32.mul (i32.load (i32.const 96)) (i32.const 10))))))
          (if (i32.eq (local.get $case) (i32.const {READ}))
            (then (return (call $read (i32.const 0) (i32.const 64) (i32.const 1)))))
          (call $ppoll (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 8)))
        (func (export "_start")
          (call $exit (call $reenter (i32.const {case})))))"#
    ))
    .unwrap()
}

fn machine() -> Machine {
    Machine::builder()
        .instantiation_hook(Arc::new(Reenter))
        .build()
}

/// Stdio whose stdout tells `ready` when the guest prints its line.
fn stdio(ready: Arc<tokio::sync::Notify>) -> Stdio {
    Stdio::from_fns(
        move |out| {
            if out == b"ready\n" {
                ready.notify_one();
            }
        },
        |_| {},
    )
}

fn config(stdio: Stdio) -> ProcessConfig {
    ProcessConfig {
        args: vec!["reentry".into()],
        env: vec![],
        stdio,
    }
}

async fn within<F: Future>(future: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(10), future)
        .await
        .expect("the guest is still waiting")
}

#[tokio::test]
async fn a_reentered_guest_waits_for_timeouts() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let machine = machine();
            for case in [SLEEP, FUTEX, EPOLL] {
                let ready = Arc::new(tokio::sync::Notify::new());
                let status = within(machine.run_process(&guest(case), config(stdio(ready)))).await;
                assert_eq!(status.unwrap(), 0, "case {case}");
            }
        })
        .await;
}

/// WASIX v2 exposes waitid. Let a vfork child
/// exec a sleeper, then reap it from inside the synchronous callback.
#[tokio::test]
async fn a_reentered_guest_waits_for_its_child() {
    let child = wat::parse_str(r#"(module
        (import "wasixv2" "clock_nanosleep_time64" (func $sleep (param i32 i32 i32 i32) (result i32)))
        (import "wasixv2" "exit_group" (func $exit (param i32)))
        (memory (export "memory") 1)
        (func (export "_start")
          (i64.store (i32.const 24) (i64.const 30000000))
          (drop (call $sleep (i32.const 1) (i32.const 0) (i32.const 16) (i32.const 0)))
          (call $exit (i32.const 42))))"#).unwrap();
    let parent = wat::parse_str(r#"(module
        (import "wasixv2" "clone" (func $clone (param i32 i32 i32 i32 i32) (result i32)))
        (import "wasixv2" "execve" (func $exec (param i32 i32 i32) (result i32)))
        (import "wasixv2" "waitid" (func $wait (param i32 i32 i32 i32 i32) (result i32)))
        (import "wasixv2" "exit_group" (func $exit (param i32)))
        (import "custom" "reenter" (func $reenter (param i32) (result i32)))
        (memory (export "memory") 1)
        (data (i32.const 16) "/bin/child\00")
        (data (i32.const 64) "\10\00\00\00\00\00\00\00")
        (tag $continued (param i32))
        (func (export "wasixv2_vfork_return") (param i32) (throw $continued (local.get 0)))
        (func (export "wait") (param $pid i32) (result i32)
          (drop (call $wait (i32.const 1) (local.get $pid) (i32.const 512) (i32.const 4) (i32.const 0)))
          (i32.load (i32.const 532)))
        (func (export "_start")
          (block $parent (result i32)
            (try_table (catch $continued $parent)
              (drop (call $clone (i32.const 0x4111) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0)))
              (drop (call $exec (i32.const 16) (i32.const 64) (i32.const 0)))
              (call $exit (i32.const 101)))
            unreachable)
          call $reenter call $exit))"#).unwrap();
    tokio::task::LocalSet::new()
        .run_until(async {
            let mut machine = machine();
            machine
                .install_commands([("child".into(), wasix_runtime::OwnedBuffer::from(child))])
                .await
                .unwrap();
            let status = within(machine.run(&parent, Stdio::from_fns(|_| {}, |_| {}))).await;
            assert_eq!(status.unwrap(), 42);
        })
        .await;
}

/// The read ends once another thread writes what it waits for.
#[tokio::test]
async fn a_reentered_guest_reads_what_another_thread_writes() {
    // The signal handler adds 10 to the result. The interrupted read
    // returns -EINTR, while SA_RESTART reads the byte sent later.
    for (case, expected) in [(READ, 1), (INTERRUPT, 6), (RESTART, 11)] {
        tokio::task::LocalSet::new()
            .run_until(async {
                let machine = machine();
                let ready = Arc::new(tokio::sync::Notify::new());
                let (reader, writer) = std::io::pipe().unwrap();
                let mut stdio = stdio(ready.clone());
                stdio.stdin = Arc::new(BlockingSource::new(reader));
                let writer = Arc::new(Mutex::new(writer));
                let wasm = guest(case);
                let run = machine.run_process(&wasm, config(stdio));
                let write = async {
                    ready.notified().await;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    if case != READ {
                        machine.signal(wlk_abi::Signal::SIGUSR1.0).unwrap();
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                    if case != INTERRUPT {
                        writer.lock().unwrap().write_all(b"x").unwrap();
                    }
                };
                let (status, ()) = within(async { tokio::join!(run, write) }).await;
                assert_eq!(status.unwrap(), expected, "case {case}");
            })
            .await;
    }
}

/// A signal's default action and a kill end the guest while it waits, with their status.
#[tokio::test]
async fn a_reentered_guest_waiting_for_a_signal_takes_it() {
    for (signal, status) in [
        (wlk_abi::Signal::SIGTERM, 143),
        (wlk_abi::Signal::SIGKILL, 137),
    ] {
        tokio::task::LocalSet::new()
            .run_until(async {
                let machine = machine();
                let ready = Arc::new(tokio::sync::Notify::new());
                let wasm = guest(PPOLL);
                let run = machine.run_process(&wasm, config(stdio(ready.clone())));
                let send = async {
                    ready.notified().await;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    machine.signal(signal.0).unwrap();
                };
                let (ended, ()) = within(async { tokio::join!(run, send) }).await;
                assert_eq!(ended.unwrap(), status, "{signal:?}");
            })
            .await;
    }
}
