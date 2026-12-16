//! Guests that wait in the extensions `wasmer run` can give them (windows, audio and video):
//! what the kernel sends them ends the wait, and the client's other commands go on meanwhile.
#![cfg(any(feature = "gui", feature = "media"))]

use std::time::Duration;

use tempfile::TempDir;
use wasmer_sdk::{CacheConfig, Package, Result, Sandbox, SandboxBuilder, Stdio, Wasmer};
use wasmer_sdk::{ProcessHandle, WasmerConfig};

fn wasm(wat: &str) -> Vec<u8> {
    wasmer::wat2wasm(wat.as_bytes()).unwrap().into_owned()
}

/// Opens an instance of `api`, then waits for its events for ever.
fn waits(api: &str, prefix: &str) -> Vec<u8> {
    wasm(&format!(
        r#"(module
          (import "wasixv2" "exit_group" (func $exit_group (param i32)))
          (import "{api}" "{prefix}CreateInstance" (func $create (param i32 i32) (result i32)))
          (import "{api}" "{prefix}InstanceWaitEvents"
            (func $wait (param i32 i64 i32) (result i32)))
          (memory (export "memory") 1)
          (func (export "_start")
            (if (i32.ne (call $create (i32.const 0) (i32.const 16)) (i32.const 1))
              (then (call $exit_group (i32.const 3)) unreachable))
            (loop $again
              (br_if $again (i32.eq
                (call $wait (i32.load (i32.const 16)) (i64.const -1) (i32.const 32))
                (i32.const 1))))
            (call $exit_group (i32.const 4))
            unreachable))"#
    ))
}

const EXITS: &str = r#"(module
  (import "wasixv2" "exit_group" (func $exit_group (param i32)))
  (memory (export "memory") 1)
  (func (export "_start") (call $exit_group (i32.const 7)) unreachable))"#;

async fn client() -> Result<(Wasmer, TempDir, Package)> {
    let state = TempDir::new().unwrap();
    let client = Wasmer::with_config(WasmerConfig {
        cache: CacheConfig {
            root: state.path().to_owned(),
            ..Default::default()
        },
        ..WasmerConfig::default()
    })?;
    let exits = client.packages().load(wasm(EXITS)).await?;
    Ok((client, state, exits))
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

async fn check(
    guest: Vec<u8>,
    with_api: impl FnOnce(SandboxBuilder) -> SandboxBuilder,
) -> Result<()> {
    let (client, _state, exits) = client().await?;
    let guest = client.packages().load(guest).await?;
    let sandbox = client
        .sandboxes()
        .create()
        .package(guest.clone())
        .package(exits.clone());
    let sandbox = with_api(sandbox).await?;
    let signalled = ends_while_waiting(&sandbox, &guest, &exits, |process| {
        process.signal(15).unwrap();
    });
    assert_eq!(signalled.await?, 128 + 15);
    let killed = ends_while_waiting(&sandbox, &guest, &exits, ProcessHandle::kill);
    assert_eq!(killed.await?, 128 + 9);
    sandbox.close().await?;
    client.shutdown().await
}

#[cfg(feature = "gui")]
#[tokio::test(flavor = "multi_thread")]
async fn a_guest_that_waits_for_gui_events_can_be_ended() -> Result<()> {
    let context = wasmer_gui::GuiCtx::default();
    let extensions = context.extension();
    check(waits("wasmer_gui_v0", "wgui"), |sandbox| {
        sandbox.extension(extensions)
    })
    .await?;
    assert_eq!(context.usage().instances, 0, "nothing of them is left");
    Ok(())
}

#[cfg(feature = "media")]
#[tokio::test(flavor = "multi_thread")]
async fn a_guest_that_waits_for_media_events_can_be_ended() -> Result<()> {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use wasmer_media::{MediaExtension, headless::Headless};

    let handlers = Arc::new(AtomicUsize::new(0));
    let made = handlers.clone();
    check(waits("wasmer_media_v0", "wmedia"), |sandbox| {
        sandbox.extension_per_command(move |_| {
            made.fetch_add(1, Ordering::Relaxed);
            MediaExtension::new(Arc::new(Headless::default()))
        })
    })
    .await?;
    // Two that wait, and one beside each.
    assert_eq!(handlers.load(Ordering::Relaxed), 4, "one for each command");
    Ok(())
}

/// Plain WebAssembly has no system interface, and gets the host APIs all the same.
#[cfg(feature = "gui")]
#[test]
fn a_plain_module_gets_the_gui_when_the_run_enables_it() {
    use assert_cmd::cargo::cargo_bin_cmd;
    use predicates::str::contains;

    let dir = TempDir::new().unwrap();
    let module = dir.path().join("plain.wat");
    let plain = r#"(module
      (import "wasmer_gui_v0" "wguiCreateInstance" (func $create (param i32 i32) (result i32)))
      (memory (export "memory") 1)
      (func (export "make") (result i32) (call $create (i32.const 0) (i32.const 16))))"#;
    std::fs::write(&module, plain).unwrap();

    cargo_bin_cmd!("wasmer")
        .args(["run", "--experimental-gui", "--invoke", "make"])
        .arg(&module)
        .assert()
        .success()
        .stdout("1\n");
    cargo_bin_cmd!("wasmer")
        .args(["run", "--invoke", "make"])
        .arg(&module)
        .assert()
        .failure()
        .stderr(contains("Re-run with `--experimental-gui`"));
}
