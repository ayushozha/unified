//! The sandbox and command options `wasmer run` runs on: host mounts, a sandbox without
//! `/workspace`, guest-path and precompiled commands, command overrides, module checks
//! and signals.
#![cfg(feature = "wasix")]

use std::time::Duration;

use tempfile::TempDir;
use wasmer_sdk::{
    CacheConfig, Directory, ModuleObserver, ModulePhase, ModuleValidator, MountMode, Package,
    Result, Stdio, Wasmer, WasmerConfig,
};

/// Prints the file whose path is at offset 16, then exits with 0, or with 1 when it cannot
/// open it.
fn cat(path: &str) -> Vec<u8> {
    wat::parse_str(format!(
        r#"(module
          (import "wasixv2" "openat" (func $openat (param i32 i32 i32 i32) (result i32)))
          (import "wasixv2" "read" (func $read (param i32 i32 i32) (result i32)))
          (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
          (import "wasixv2" "exit_group" (func $exit_group (param i32)))
          (memory (export "memory") 1)
          (data (i32.const 16) "{path}\00")
          (func (export "_start") (local $fd i32) (local $n i32)
            (local.set $fd (call $openat (i32.const -100) (i32.const 16) (i32.const 0) (i32.const 0)))
            (if (i32.lt_s (local.get $fd) (i32.const 0))
              (then (call $exit_group (i32.const 1)) unreachable))
            (local.set $n (call $read (local.get $fd) (i32.const 1024) (i32.const 1024)))
            (drop (call $write (i32.const 1) (i32.const 1024) (local.get $n)))
            (call $exit_group (i32.const 0))
            unreachable))"#
    ))
    .unwrap()
}

/// Prints its working directory.
const PWD: &str = r#"(module
  (import "wasixv2" "getcwd" (func $getcwd (param i32 i32) (result i32)))
  (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
  (import "wasixv2" "exit_group" (func $exit_group (param i32)))
  (memory (export "memory") 1)
  (func (export "_start") (local $n i32)
    (local.set $n (call $getcwd (i32.const 64) (i32.const 512)))
    ;; The length counts the terminating NUL.
    (drop (call $write (i32.const 1) (i32.const 64) (i32.sub (local.get $n) (i32.const 1))))
    (call $exit_group (i32.const 0))
    unreachable))"#;

/// Prints `text` and exits with 0.
fn echo(text: &str) -> Vec<u8> {
    wat::parse_str(format!(
        r#"(module
          (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
          (import "wasixv2" "exit_group" (func $exit_group (param i32)))
          (memory (export "memory") 1)
          (data (i32.const 16) "{text}")
          (func (export "_start")
            (drop (call $write (i32.const 1) (i32.const 16) (i32.const {})))
            (call $exit_group (i32.const 0))
            unreachable))"#,
        text.len()
    ))
    .unwrap()
}

/// Spins until a signal ends it.
const SPIN: &str = r#"(module
  (import "wasixv2" "sched_yield" (func $yield (result i32)))
  (memory (export "memory") 1)
  (func (export "_start") (loop (drop (call $yield)) (br 0))))"#;

fn client(config: WasmerConfig) -> (Wasmer, TempDir) {
    let state = TempDir::new().unwrap();
    let client = Wasmer::with_config(WasmerConfig {
        cache: CacheConfig {
            root: state.path().to_owned(),
            ..Default::default()
        },
        ..config
    })
    .unwrap();
    (client, state)
}

async fn load(client: &Wasmer, wasm: Vec<u8>) -> Result<Package> {
    client.packages().load(wasm).await
}

#[tokio::test(flavor = "multi_thread")]
async fn host_directories_mount_read_only_and_cover_the_root() -> Result<()> {
    let (client, _state) = client(WasmerConfig::default());
    let data = TempDir::new().unwrap();
    std::fs::write(data.path().join("input.txt"), "from the host").unwrap();
    let root = TempDir::new().unwrap();
    std::fs::write(root.path().join("motd"), "a root layer").unwrap();
    let reader = load(&client, cat("/data/input.txt")).await?;
    let root_reader = load(&client, cat("/motd")).await?;
    let sandbox = client
        .sandboxes()
        .create()
        .package(reader.clone())
        .package(root_reader.clone())
        .mount_host_dir("/data", data.path(), MountMode::ReadOnly)
        .mount_host_dir("/", root.path(), MountMode::ReadOnly)
        .await?;
    assert_eq!(
        sandbox.command(reader).run().await?.text()?,
        "from the host"
    );
    assert_eq!(
        sandbox.command(root_reader).run().await?.text()?,
        "a root layer"
    );
    sandbox.close().await?;

    let error = client
        .sandboxes()
        .create()
        .mount_host_dir("/data", data.path().join("missing"), MountMode::ReadOnly)
        .await
        .unwrap_err();
    assert_eq!(error.code(), "INVALID_ARGUMENT", "{error}");
    client.shutdown().await
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_workspace_commands_start_in_the_default_directory() -> Result<()> {
    let (client, _state) = client(WasmerConfig::default());
    let pwd = load(&client, wat::parse_str(PWD).unwrap()).await?;
    let with = client.sandboxes().create().package(pwd.clone()).await?;
    assert_eq!(with.command(pwd.clone()).run().await?.text()?, "/workspace");
    let without = client
        .sandboxes()
        .create()
        .package(pwd.clone())
        .workspace(false)
        .await?;
    assert_eq!(without.command(pwd.clone()).run().await?.text()?, "/");
    assert_eq!(
        without
            .command(pwd.clone())
            .default_dir("/tmp")
            .run()
            .await?
            .text()?,
        "/tmp"
    );
    assert_eq!(
        without
            .command(pwd)
            .default_dir("/tmp")
            .current_dir("/dev")
            .run()
            .await?
            .text()?,
        "/dev"
    );
    with.close().await?;
    without.close().await?;
    let error = client
        .sandboxes()
        .create()
        .workspace(false)
        .file("seed.txt", "x")
        .await
        .unwrap_err();
    assert_eq!(error.code(), "INVALID_ARGUMENT", "{error}");

    // Only the sandbox's own `/workspace` reserves the path.
    let workspace = |enabled| {
        client.sandboxes().create().workspace(enabled).mount(
            "/workspace",
            Directory::new(),
            MountMode::ReadWrite,
        )
    };
    let error = workspace(true).await.unwrap_err();
    assert_eq!(error.code(), "INVALID_PATH", "{error}");
    workspace(false).await?.close().await?;
    client.shutdown().await
}

#[tokio::test(flavor = "multi_thread")]
async fn overrides_win_in_bin_and_guest_paths_run_files() -> Result<()> {
    let (client, _state) = client(WasmerConfig::default());
    let package = load(&client, echo("from the package")).await?;
    let command = package.commands().remove(0);
    let sandbox = client
        .sandboxes()
        .create()
        .package(package.clone())
        .override_command(command.clone(), echo("from the override"))
        .await?;
    let path = format!("/bin/{command}");
    assert_eq!(
        sandbox.command(path.as_str()).run().await?.text()?,
        "from the override"
    );
    let error = sandbox.command("/bin/missing").run().await.unwrap_err();
    assert_eq!(error.code(), "EXECUTION_ERROR", "{error}");
    sandbox.close().await?;
    let error = client
        .sandboxes()
        .create()
        .override_command("a/b", echo("x"))
        .await
        .unwrap_err();
    assert_eq!(error.code(), "INVALID_ARGUMENT", "{error}");
    client.shutdown().await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_supplied_module_is_not_installed() -> Result<()> {
    let (client, _state) = client(WasmerConfig::default());
    // It exits with 0 only if `/bin/main` exists.
    let finds_main = cat("/bin/main");
    let package = load(&client, finds_main.clone()).await?;
    let installed = client.sandboxes().create().package(package.clone()).await?;
    let output = installed.command(package).output().await?;
    assert_eq!(output.status.code(), 0, "a package installs its command");

    let empty = client.sandboxes().create().await?;
    let output = empty.command_wasm("prog.wasm", finds_main).output().await?;
    assert_eq!(
        output.status.code(),
        1,
        "a supplied module installs nothing"
    );
    let output = empty
        .command_wasm("echo.wasm", echo("supplied"))
        .run()
        .await?;
    assert_eq!(output.text()?, "supplied");
    // A module without imports starts too.
    let plain = wat::parse_str(r#"(module (memory (export "memory") 1) (func (export "_start")))"#)
        .unwrap();
    empty.command_wasm("plain.wasm", plain).run().await?;
    installed.close().await?;
    empty.close().await?;
    client.shutdown().await
}

#[tokio::test(flavor = "multi_thread")]
async fn precompiled_modules_run_and_every_module_is_checked() -> Result<()> {
    use wasmer::sys::{Cranelift, EngineBuilder};
    let rejected = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let validator = {
        let rejected = rejected.clone();
        ModuleValidator::new(move |module| {
            if module.exports().any(|export| export.name() == "forbidden") {
                rejected.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                anyhow::bail!("this module exports `forbidden`");
            }
            Ok(())
        })
    };
    let (client, _state) = client(WasmerConfig {
        validate_module: Some(validator),
        ..WasmerConfig::default()
    });
    let sandbox = client.sandboxes().create().await?;
    let engine: wasmer::Engine = EngineBuilder::new(Cranelift::default()).engine().into();
    let module = wasmer::Module::new(&engine, echo("precompiled")).unwrap();
    let output = sandbox
        .command_module("hello.wasm", engine.clone(), module)
        .run()
        .await?;
    assert_eq!(output.text()?, "precompiled");

    let forbidden = wat::parse_str(
        r#"(module (memory (export "memory") 1) (func (export "forbidden"))
            (func (export "_start")))"#,
    )
    .unwrap();
    let error = sandbox
        .command_module(
            "forbidden.wasm",
            engine.clone(),
            wasmer::Module::new(&engine, &forbidden).unwrap(),
        )
        .run()
        .await
        .unwrap_err();
    assert!(error.to_string().contains("forbidden"), "{error}");
    let package = load(&client, forbidden).await?;
    let compiled = client.sandboxes().create().package(package.clone()).await?;
    let error = compiled.command(package).run().await.unwrap_err();
    assert!(error.to_string().contains("forbidden"), "{error}");
    assert_eq!(rejected.load(std::sync::atomic::Ordering::SeqCst), 2);
    sandbox.close().await?;
    compiled.close().await?;
    client.shutdown().await
}

/// A module without imports compiles before its process starts. Here that compile cannot
/// end until another command of the client has run.
#[tokio::test(flavor = "multi_thread")]
async fn a_compile_does_not_hold_up_other_commands() -> Result<()> {
    let (entered, compiling) = tokio::sync::oneshot::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let gate = std::sync::Mutex::new(Some((entered, released)));
    let validator = ModuleValidator::new(move |module| {
        if module.exports().any(|export| export.name() == "slow")
            && let Some((entered, released)) = gate.lock().unwrap().take()
        {
            let _ = entered.send(());
            let _ = released.recv();
        }
        Ok(())
    });
    let (client, _state) = client(WasmerConfig {
        validate_module: Some(validator),
        ..WasmerConfig::default()
    });
    let slow = wat::parse_str(
        r#"(module (memory (export "memory") 1) (func (export "slow"))
            (func (export "_start")))"#,
    )
    .unwrap();
    let slow = load(&client, slow).await?;
    let quick = load(&client, echo("quick")).await?;
    let sandbox = client
        .sandboxes()
        .create()
        .package(slow.clone())
        .package(quick.clone())
        .await?;
    let mut command = sandbox.command(slow);
    let running = tokio::spawn(async move { command.run().await });
    compiling.await.unwrap();
    let mut command = sandbox.command(quick);
    let output = tokio::time::timeout(Duration::from_secs(20), command.run()).await;
    // Before the assertion, so that a failure does not leave the compile waiting.
    release.send(()).unwrap();
    let output = output.expect("the command ran during the other's compile")?;
    assert_eq!(output.text()?, "quick");
    running.await.unwrap()?;
    sandbox.close().await?;
    client.shutdown().await
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_runs_compile_a_module_once_and_report_it() -> Result<()> {
    let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let observer = {
        let events = events.clone();
        ModuleObserver::new(move |progress| {
            if progress.phase == ModulePhase::Loading {
                // Long enough for the other run to look in the cache too, if it could.
                std::thread::sleep(Duration::from_millis(200));
            }
            events.lock().unwrap().push(progress);
        })
    };
    let (client, _state) = client(WasmerConfig {
        module_progress: Some(observer),
        ..WasmerConfig::default()
    });
    let package = load(
        &client,
        wat::parse_str(r#"(module (memory (export "memory") 1) (func (export "_start")))"#)
            .unwrap(),
    )
    .await?;
    let sandbox = client.sandboxes().create().package(package.clone()).await?;
    let (mut first, mut second) = (sandbox.command(package.clone()), sandbox.command(package));
    let (first, second) = tokio::join!(first.run(), second.run());
    first?;
    second?;

    let events = std::mem::take(&mut *events.lock().unwrap());
    assert!(events.iter().all(|event| event.module == events[0].module));
    assert_eq!(events[0].module.len(), 8);
    let phases: Vec<_> = events.iter().map(|event| event.phase).collect();
    let end = phases
        .iter()
        .position(|phase| *phase == ModulePhase::Finished)
        .unwrap();
    // Only the first load compiles; on Windows, V8 reports no steps.
    #[cfg(not(target_os = "windows"))]
    assert!(
        phases[..end]
            .iter()
            .any(|phase| matches!(phase, ModulePhase::Compiling { .. })),
        "{phases:?}"
    );
    assert_eq!(
        phases[end + 1..],
        [ModulePhase::Loading, ModulePhase::Finished],
        "{phases:?}"
    );
    sandbox.close().await?;
    client.shutdown().await
}

#[tokio::test(flavor = "multi_thread")]
async fn signals_reach_the_process() -> Result<()> {
    let (client, _state) = client(WasmerConfig::default());
    let spin = load(&client, wat::parse_str(SPIN).unwrap()).await?;
    let sandbox = client.sandboxes().create().package(spin.clone()).await?;
    let mut process = sandbox
        .command(spin)
        .stdout(Stdio::Null)
        .stderr(Stdio::Null)
        .spawn()
        .await?;
    let handle = process.handle();
    assert!(handle.signal(1234).is_err(), "not a signal");
    tokio::time::sleep(Duration::from_millis(50)).await;
    handle.signal(15)?;
    let output = tokio::time::timeout(Duration::from_secs(10), process.wait())
        .await
        .expect("SIGTERM ends a guest without a handler")?;
    assert_eq!(output.status.code(), 128 + 15);
    // After the process ends, signals are dropped.
    handle.signal(15)?;
    assert!(!handle.signal_foreground(2)?);
    handle.hang_up_console();
    sandbox.close().await?;
    client.shutdown().await
}
