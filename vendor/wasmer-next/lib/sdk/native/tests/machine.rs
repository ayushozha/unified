//! The machine options of a sandbox reach every command it runs: user, init, `uname`.
#![cfg(feature = "wasix")]

use tempfile::TempDir;
use wasmer_sdk::wasix::{Uname, Wasix};
use wasmer_sdk::{CacheConfig, Package, Result, Sandbox, Wasmer, WasmerConfig};

/// Prints `uname -n` and `uname -r`, space-separated, and exits with its effective uid
/// (the guest of `lib/wasix/runtime/tests/machine.rs`).
const UNAME_WAT: &str = r#"
  (module
    (import "wasixv2" "uname" (func $uname (param i32) (result i32)))
    (import "wasixv2" "geteuid" (func $geteuid (result i32)))
    (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
    (import "wasixv2" "exit_group" (func $exit_group (param i32)))
    (memory (export "memory") 1)
    (data (i32.const 8) " ")

    (func $strlen (param $p i32) (result i32) (local $n i32)
      (block $done
        (loop $next
          (br_if $done (i32.eqz (i32.load8_u (i32.add (local.get $p) (local.get $n)))))
          (local.set $n (i32.add (local.get $n) (i32.const 1)))
          (br $next)))
      (local.get $n))

    (func $print (param $p i32)
      (drop (call $write (i32.const 1) (local.get $p) (call $strlen (local.get $p)))))

    (func (export "_start")
      (drop (call $uname (i32.const 1024)))
      ;; nodename is the second 65-byte field, release the third.
      (call $print (i32.const 1089))
      (drop (call $write (i32.const 1) (i32.const 8) (i32.const 1)))
      (call $print (i32.const 1154))
      (call $exit_group (call $geteuid))
      unreachable))
"#;

/// Exits with its parent's pid, plus 16 when it is pid 1 itself: 1 under an init
/// (whose child it is), 16 without one (pid 1, with no parent).
const PID_WAT: &str = r#"
  (module
    (import "wasixv2" "getpid" (func $getpid (result i32)))
    (import "wasixv2" "getppid" (func $getppid (result i32)))
    (import "wasixv2" "exit_group" (func $exit_group (param i32)))
    (memory (export "memory") 1)
    (func (export "_start")
      (call $exit_group
        (i32.add
          (call $getppid)
          (i32.mul (i32.eq (call $getpid) (i32.const 1)) (i32.const 16))))
      unreachable))
"#;

fn client() -> (Wasmer, TempDir) {
    let state = TempDir::new().unwrap();
    let client = Wasmer::with_config(WasmerConfig {
        cache: CacheConfig {
            root: state.path().to_owned(),
            ..Default::default()
        },
        ..WasmerConfig::default()
    })
    .unwrap();
    (client, state)
}

async fn run(sandbox: &Sandbox, package: &Package) -> Result<(i32, String)> {
    let output = sandbox.command(package.clone()).output().await?;
    Ok((output.status.code(), output.stdout.text()?))
}

#[tokio::test(flavor = "multi_thread")]
async fn user_and_uname_reach_every_command() -> Result<()> {
    let (client, _state) = client();
    let guest = client
        .packages()
        .load(wat::parse_str(UNAME_WAT).unwrap())
        .await?;
    let sandbox = client
        .sandboxes()
        .create()
        .package(guest.clone())
        .extension(
            Wasix::new().user(42, 42).uname(
                Uname::default()
                    .with_nodename("box")
                    .and_then(|uname| uname.with_release("6.1.0"))
                    .unwrap(),
            ),
        )
        .await?;
    // Each command boots its own machine; both get the options.
    for _ in 0..2 {
        assert_eq!(run(&sandbox, &guest).await?, (42, "box 6.1.0".into()));
    }
    let defaults = client.sandboxes().create().package(guest.clone()).await?;
    assert_eq!(
        run(&defaults, &guest).await?,
        (1, "localhost 7.2.0-wasixv2".into())
    );
    sandbox.close().await?;
    defaults.close().await?;
    client.shutdown().await
}

#[tokio::test(flavor = "multi_thread")]
async fn init_can_be_turned_off() -> Result<()> {
    let (client, _state) = client();
    let guest = client
        .packages()
        .load(wat::parse_str(PID_WAT).unwrap())
        .await?;
    let with_init = client.sandboxes().create().package(guest.clone()).await?;
    let without = client
        .sandboxes()
        .create()
        .package(guest.clone())
        .extension(Wasix::new().init(false))
        .await?;
    assert_eq!(run(&with_init, &guest).await?.0, 1);
    assert_eq!(run(&without, &guest).await?.0, 16);
    with_init.close().await?;
    without.close().await?;
    client.shutdown().await
}

#[tokio::test(flavor = "multi_thread")]
async fn invalid_machine_options_fail_sandbox_creation() -> Result<()> {
    let (client, _state) = client();
    let error = client
        .sandboxes()
        .create()
        .extension(Wasix::new().user(u32::MAX, 0))
        .await
        .unwrap_err();
    assert_eq!(error.code(), "INVALID_ARGUMENT", "{error}");
    client.shutdown().await
}
