//! The extensions a sandbox gives its commands: a guest that waits in an extension's import
//! is ended by what the kernel sends it, and the client's other commands go on meanwhile.
#![cfg(feature = "wasix")]

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use tempfile::TempDir;
use wasmer::{
    AsStoreMut, AsyncEnv, Function, FunctionEnv, FunctionEnvMut, Imports, Module, RuntimeError,
    StoreMut,
};
use wasmer_sdk::{
    CacheConfig, InstanceAttachment, InstanceContext, InstanceExtension, Package, ProcessHandle,
    Result, Sandbox, SandboxBuilder, Stdio, Wasmer, WasmerConfig,
};

/// Gives guests `host.wait`, which holds their thread until the kernel has work for it, as
/// a host API that waits outside the kernel does.
struct Waits;

impl InstanceExtension for Waits {
    fn provides_import(&self, namespace: &str, name: &str) -> bool {
        (namespace, name) == ("host", "wait")
    }

    fn prepare_imports(
        &self,
        module: &Module,
        store: &mut StoreMut<'_>,
        context: &Arc<dyn InstanceContext>,
        imports: &mut Imports,
    ) -> Result<Option<Box<dyn InstanceAttachment>>, RuntimeError> {
        if module.imports().any(|import| import.module() == "host") {
            let env = FunctionEnv::new(store, context.clone());
            imports.define(
                "host",
                "wait",
                Function::new_typed_with_env(store, &env, wait),
            );
        }
        Ok(None)
    }
}

/// Returns 1 once the kernel has work for the thread, which it runs on the way back.
fn wait(mut env: FunctionEnvMut<'_, Arc<dyn InstanceContext>>) -> i32 {
    let context = env.data().clone();
    let work = context.pending_work(&mut env.as_store_mut());
    while !work.is_pending() {
        std::thread::sleep(Duration::from_millis(10));
    }
    1
}

/// Gives guests a `host.wait` like [`Waits`]'s that lets the work in on its way back, through
/// the runtime's own yield, as the window and media bindings do.
struct LetsWorkIn;

impl InstanceExtension for LetsWorkIn {
    fn provides_import(&self, namespace: &str, name: &str) -> bool {
        (namespace, name) == ("host", "wait")
    }

    fn prepare_imports(
        &self,
        module: &Module,
        store: &mut StoreMut<'_>,
        context: &Arc<dyn InstanceContext>,
        imports: &mut Imports,
    ) -> Result<Option<Box<dyn InstanceAttachment>>, RuntimeError> {
        if module.imports().any(|import| import.module() == "host") {
            let yields = context
                .system_yield(store)
                .expect("the runtime gives its extensions its yield");
            let env = FunctionEnv::new(store, (context.clone(), yields));
            imports.define(
                "host",
                "wait",
                Function::new_typed_async(store, &env, lets_work_in),
            );
        }
        Ok(None)
    }
}

/// [`wait`], and then the runtime's yield, which runs the work or ends the guest.
async fn lets_work_in(
    cx: &mut AsyncEnv<(Arc<dyn InstanceContext>, Function)>,
) -> Result<i32, RuntimeError> {
    let (work, yields) = cx.with(|mut env| {
        let (context, yields) = env.data().clone();
        (context.pending_work(&mut env.as_store_mut()), yields)
    });
    while !work.is_pending() {
        std::thread::sleep(Duration::from_millis(10));
    }
    yields.call_async(cx, &[]).await?;
    Ok(1)
}

/// Waits in `host.wait` for ever.
const WAITS: &str = r#"(module
  (import "wasixv2" "exit_group" (func $exit_group (param i32)))
  (import "host" "wait" (func $wait (result i32)))
  (memory (export "memory") 1)
  (func (export "_start")
    (loop $again (br_if $again (i32.eq (call $wait) (i32.const 1))))
    (call $exit_group (i32.const 4))
    unreachable))"#;

const EXITS: &str = r#"(module
  (import "wasixv2" "exit_group" (func $exit_group (param i32)))
  (memory (export "memory") 1)
  (func (export "_start") (call $exit_group (i32.const 7)) unreachable))"#;

async fn client() -> Result<(Wasmer, TempDir, Package, Package)> {
    let state = TempDir::new().unwrap();
    let client = Wasmer::with_config(WasmerConfig {
        cache: CacheConfig {
            root: state.path().to_owned(),
            ..Default::default()
        },
        ..WasmerConfig::default()
    })?;
    let packages = client.packages();
    let waits = packages.load(wat::parse_str(WAITS).unwrap()).await?;
    let exits = packages.load(wat::parse_str(EXITS).unwrap()).await?;
    Ok((client, state, waits, exits))
}

/// Runs `guest` until it waits, runs `exits` beside it, and ends `guest` with `end`.
async fn ends_while_waiting(
    sandbox: &Sandbox,
    guest: &Package,
    exits: &Package,
    end: impl FnOnce(&ProcessHandle),
) -> Result<i32> {
    let mut process = sandbox
        .command(guest.clone())
        .stdout(Stdio::Null)
        .stderr(Stdio::Null)
        .spawn()
        .await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(process.try_wait()?.is_none(), "the guest waits");

    let mut beside = sandbox.command(exits.clone());
    let beside = tokio::time::timeout(Duration::from_secs(10), beside.output())
        .await
        .expect("a waiting guest does not hold up another command")?;
    assert_eq!(beside.status.code(), 7);

    end(&process.handle());
    let output = tokio::time::timeout(Duration::from_secs(5), process.wait())
        .await
        .expect("the wait ends")?;
    Ok(output.status.code())
}

/// A guest that waits in the extension `with_extension` adds is ended by a signal, and by a kill.
async fn check(with_extension: impl FnOnce(SandboxBuilder) -> SandboxBuilder) -> Result<()> {
    let (client, _state, waits, exits) = client().await?;
    let sandbox = client
        .sandboxes()
        .create()
        .package(waits.clone())
        .package(exits.clone());
    let sandbox = with_extension(sandbox).await?;
    let signalled = ends_while_waiting(&sandbox, &waits, &exits, |process| {
        process.signal(15).unwrap();
    });
    assert_eq!(signalled.await?, 128 + 15);
    let killed = ends_while_waiting(&sandbox, &waits, &exits, ProcessHandle::kill);
    assert_eq!(killed.await?, 128 + 9);
    sandbox.close().await?;
    client.shutdown().await
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    not(unix),
    ignore = "needs the engine to interrupt a busy guest: docs/architecture/execution.md#busy-guests"
)]
async fn a_guest_that_waits_in_an_extension_can_be_ended() -> Result<()> {
    check(|sandbox| sandbox.extension(Waits)).await
}

/// An extension that lets the work in needs no engine that interrupts the guest.
#[tokio::test(flavor = "multi_thread")]
async fn a_guest_that_waits_in_an_extension_that_lets_work_in_can_be_ended() -> Result<()> {
    check(|sandbox| sandbox.extension(LetsWorkIn)).await
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    not(unix),
    ignore = "needs the engine to interrupt a busy guest: docs/architecture/execution.md#busy-guests"
)]
async fn each_command_gets_an_extension_of_its_own() -> Result<()> {
    let extensions = Arc::new(AtomicUsize::new(0));
    let made = extensions.clone();
    check(|sandbox| {
        sandbox.extension_per_command(move |_| {
            made.fetch_add(1, Ordering::Relaxed);
            Waits
        })
    })
    .await?;
    // Two that wait, and one beside each.
    assert_eq!(
        extensions.load(Ordering::Relaxed),
        4,
        "one for each command"
    );
    Ok(())
}

/// What one command's extension asks of the sandbox's runner through its scope.
mod scope {
    use std::sync::Mutex;

    use wasmer_sdk::{CommandScope, Error, ExitReason, ModuleCompiler};

    use super::*;

    /// Gives guests `host.deep`, which goes `bytes` of stack deep.
    struct Deep(usize);

    impl InstanceExtension for Deep {
        fn provides_import(&self, namespace: &str, name: &str) -> bool {
            (namespace, name) == ("host", "deep")
        }

        fn prepare_imports(
            &self,
            module: &Module,
            store: &mut StoreMut<'_>,
            _context: &Arc<dyn InstanceContext>,
            imports: &mut Imports,
        ) -> Result<Option<Box<dyn InstanceAttachment>>, RuntimeError> {
            if module.imports().any(|import| import.module() == "host") {
                let bytes = self.0;
                let deep = Function::new_typed(store, move || descend(bytes));
                imports.define("host", "deep", deep);
            }
            Ok(None)
        }
    }

    /// Uses about `bytes` of stack and returns how many frames that took.
    #[inline(never)]
    fn descend(bytes: usize) -> i32 {
        let frame = std::hint::black_box([0u8; 16 * 1024]);
        match bytes.checked_sub(frame.len()) {
            Some(rest) => 1 + descend(rest) + i32::from(frame[frame.len() - 1]),
            None => 0,
        }
    }

    /// Exits with 3 once `host.deep` returned.
    const DEEP: &str = r#"(module
  (import "wasixv2" "exit_group" (func $exit_group (param i32)))
  (import "host" "deep" (func $deep (result i32)))
  (memory (export "memory") 1)
  (func (export "_start")
    (drop (call $deep))
    (call $exit_group (i32.const 3))
    unreachable))"#;

    /// Reads standard input until it ends.
    const READS: &str = r#"(module
  (import "wasi_snapshot_preview1" "fd_read"
    (func $fd_read (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (func (export "_start")
    (i32.store (i32.const 0) (i32.const 64))
    (i32.store (i32.const 4) (i32.const 64))
    (loop $again
      (drop (call $fd_read (i32.const 0) (i32.const 0) (i32.const 1) (i32.const 8)))
      (br_if $again (i32.load (i32.const 8))))))"#;

    #[tokio::test(flavor = "multi_thread")]
    async fn a_commands_guests_run_on_the_stack_its_extension_asked_for() -> Result<()> {
        // Far more than the 2 MiB a thread gets when nothing asks.
        const DEPTH: usize = 12 * 1024 * 1024;
        let (client, _state, _, _) = client().await?;
        let deep = client
            .packages()
            .load(wat::parse_str(DEEP).unwrap())
            .await?;
        let sandbox = client
            .sandboxes()
            .create()
            .package(deep.clone())
            .extension_per_command(|scope: &mut CommandScope| {
                scope.guest_stack_size(4 * DEPTH);
                Deep(DEPTH)
            })
            .await?;
        let output = sandbox.command(deep).output().await?;
        assert_eq!(output.status.code(), 3, "{output:?}");
        sandbox.close().await?;
        client.shutdown().await
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_command_runs_on_engines_its_extension_changed() -> Result<()> {
        let (client, _state, _, exits) = client().await?;
        let changed = Arc::new(AtomicUsize::new(0));
        let count = changed.clone();
        let sandbox = client
            .sandboxes()
            .create()
            .package(exits.clone())
            .extension_per_command(move |scope: &mut CommandScope| {
                let count = count.clone();
                scope.configure_engines("counted", move |_| {
                    count.fetch_add(1, Ordering::Relaxed);
                    Ok(())
                });
                Waits
            })
            .await?;
        for _ in 0..2 {
            let output = sandbox.command(exits.clone()).output().await?;
            assert_eq!(output.status.code(), 7, "{output:?}");
        }
        // Each command made an engine of its own, where the client's others share one.
        assert_eq!(changed.load(Ordering::Relaxed), 2);
        sandbox.close().await?;

        let refused = client
            .sandboxes()
            .create()
            .package(exits.clone())
            .extension_per_command(|scope: &mut CommandScope| {
                scope.configure_engines("refused", |_| Err("no such engine".into()));
                Waits
            })
            .await?;
        let error = refused.command(exits).output().await.unwrap_err();
        assert!(
            matches!(&error, Error::Execution { message } if message.contains("no such engine")),
            "{error:?}"
        );
        refused.close().await?;
        client.shutdown().await
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_kill_calls_what_the_commands_extension_asked_for() -> Result<()> {
        let (client, _state, _, exits) = client().await?;
        let reads = client
            .packages()
            .load(wat::parse_str(READS).unwrap())
            .await?;
        let kills = Arc::new(AtomicUsize::new(0));
        let count = kills.clone();
        let sandbox = client
            .sandboxes()
            .create()
            .package(reads.clone())
            .package(exits.clone())
            .extension_per_command(move |scope: &mut CommandScope| {
                let count = count.clone();
                scope.on_kill(move || {
                    count.fetch_add(1, Ordering::Relaxed);
                });
                Waits
            })
            .await?;

        // A command that ends by itself calls nothing.
        let output = sandbox.command(exits).output().await?;
        assert_eq!(output.status.code(), 7, "{output:?}");
        assert_eq!(kills.load(Ordering::Relaxed), 0);

        let mut process = sandbox
            .command(reads)
            .stdin(Stdio::Piped)
            .stdout(Stdio::Null)
            .stderr(Stdio::Null)
            .spawn()
            .await?;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(process.try_wait()?.is_none(), "the guest reads");
        process.kill()?;
        let output = tokio::time::timeout(Duration::from_secs(10), process.wait())
            .await
            .expect("the kill ends the guest")?;
        assert_eq!(output.reason, ExitReason::Terminated, "{output:?}");
        assert_eq!(kills.load(Ordering::Relaxed), 1);
        // The command ended: a second kill reaches nothing of it.
        process.kill()?;
        assert_eq!(kills.load(Ordering::Relaxed), 1);
        sandbox.close().await?;
        client.shutdown().await
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_commands_extension_compiles_as_the_command_does() -> Result<()> {
        let (client, _state, _, exits) = client().await?;
        let compilers = Arc::new(Mutex::new(Vec::<ModuleCompiler>::new()));
        let taken = compilers.clone();
        let sandbox = client
            .sandboxes()
            .create()
            .package(exits.clone())
            .extension_per_command(move |scope: &mut CommandScope| {
                taken.lock().unwrap().push(scope.compiler());
                Waits
            })
            .await?;
        // A scope that no command was started from compiles nothing.
        let unbound = CommandScope::new().compiler();
        assert!(unbound.compile(&wat::parse_str(EXITS).unwrap()).is_err());

        let output = sandbox.command(exits).output().await?;
        assert_eq!(output.status.code(), 7, "{output:?}");
        let compiler = compilers.lock().unwrap().pop().expect("one command ran");
        let module = compiler
            .compile(&wat::parse_str(WAITS).unwrap())
            .expect("the command's loader compiles");
        // As it is: the module keeps its imports and its entry.
        assert!(module.imports().any(|import| import.module() == "host"));
        assert!(module.exports().any(|export| export.name() == "_start"));
        assert!(compiler.compile(b"not wasm").is_err());
        drop((module, compiler));
        sandbox.close().await?;
        client.shutdown().await
    }
}
