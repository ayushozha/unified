//! Force a complete host process boundary on a private workspace.
use super::{Machine, package, read, run, write};
use std::{env, fs, path::Path, process::Command, time::Instant};
use wlk_vfs::Errno;

const SCRIPT: &[u8] = b"result = 6 * 7\n";
const CHILD: &str = "root_upper::restart::open_workspace";

// Read the actual mounted data through WASIX. The package and host directory
// are selected by the embedder, never by the guest.
const READER: &str = r#"
(module
  (import "wasixv2" "openat" (func $open (param i32 i32 i32 i32) (result i32)))
  (import "wasixv2" "read" (func $read (param i32 i32 i32) (result i32)))
  (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
  (import "wasixv2" "exit_group" (func $exit (param i32)))
  (memory (export "memory") 1)
  (data (i32.const 32) "/workspace.py\00")
  (data (i32.const 64) "/state.db\00")
  (data (i32.const 80) "/gone\00")
  (data (i32.const 96) "/tmp/transient\00")
  (func $emit (param $p i32) (local $fd i32) (local $n i32)
    (local.set $fd (call $open (i32.const -100) (local.get $p) (i32.const 0) (i32.const 0)))
    (loop $again
      (local.set $n (call $read (local.get $fd) (i32.const 512) (i32.const 4096)))
      (if (i32.lt_s (local.get $n) (i32.const 0)) (then (call $exit (i32.const 1))))
      (if (local.get $n) (then
        (if (i32.ne (call $write (i32.const 1) (i32.const 512) (local.get $n)) (local.get $n))
          (then (call $exit (i32.const 2))))
        (br $again)))))
  (func (export "_start") (result i32)
    (call $emit (i32.const 32))
    (call $emit (i32.const 64))
    (if (i32.ne (call $open (i32.const -100) (i32.const 80) (i32.const 0) (i32.const 0)) (i32.const -2))
      (then (call $exit (i32.const 3))))
    (if (i32.ne (call $open (i32.const -100) (i32.const 96) (i32.const 0) (i32.const 0)) (i32.const -2))
      (then (call $exit (i32.const 4))))
    (call $exit (i32.const 0)) unreachable))
"#;

const TEMP: &str = r#"
(module
  (import "wasixv2" "openat" (func $open (param i32 i32 i32 i32) (result i32)))
  (import "wasixv2" "exit_group" (func $exit (param i32)))
  (memory (export "memory") 1)
  (data (i32.const 32) "/tmp/transient\00")
  (func (export "_start") (result i32)
    (call $exit (i32.lt_s
       (call $open (i32.const -100) (i32.const 32) (i32.const 0x41) (i32.const 384))
       (i32.const 0))) unreachable))
"#;

// Only used under the optional benchmark harness. Sample from the parent to
// avoid adding platform-specific process metrics to wasix-runtime.
fn sample(label: &str) {
    if env::var_os("UNIFIED_SAMPLE_WORKSPACE").is_some() {
        use std::io::Write;
        println!("WORKSPACE_SAMPLE {label}");
        std::io::stdout().flush().unwrap();
        let mut ack = String::new();
        std::io::stdin().read_line(&mut ack).unwrap();
        assert_eq!(ack.trim(), "ok");
    }
}

#[tokio::test]
#[ignore = "cross-process persistence fixture"]
async fn open_workspace() {
    let Some(root) = env::var_os("UNIFIED_WORKSPACE_DIR") else {
        return;
    };
    let folder = Path::new(&root);
    let phase = env::var("UNIFIED_WORKSPACE_PHASE").unwrap();
    let db = fs::read(folder.join("source.db")).unwrap();
    let path = folder.join(if phase == "control" { "other" } else { "upper" });
    assert!(matches!(phase.as_str(), "create" | "reopen" | "control"));
    sample("start");
    tokio::task::LocalSet::new()
        .run_until(async {
            let start = Instant::now();
            let mut machine = Machine::new();
            machine.set_root_upper_host_dir(&path).await.unwrap();
            machine
                .mount_root_lower(&package(false), "root")
                .await
                .unwrap();
            let mounted = start.elapsed().as_nanos();
            let root_path = machine.vfs().root();
            let root = root_path.dentry.node();
            if phase == "control" {
                assert_eq!(read(root, b"gone").await, b"lower");
                assert_eq!(read(root, b"copy").await, b"lower");
                for name in [b"state.db".as_slice(), b"workspace.py"] {
                    assert_eq!(root.lookup(name).await.err(), Some(Errno::ENOENT));
                }
                return;
            }
            if phase == "create" {
                assert_eq!(read(root, b"copy").await, b"lower");
                write(root, b"workspace.py", SCRIPT).await;
                write(root, b"state.db", &db).await;
                write(root, b"copy", b"UPPER").await;
                root.unlink(b"gone").await.unwrap();
            } else {
                assert_eq!(read(root, b"copy").await, b"UPPER");
                assert_eq!(root.lookup(b"gone").await.err(), Some(Errno::ENOENT));
            }
            let started = Instant::now();
            let (code, data) = run(machine, if phase == "create" { TEMP } else { READER }).await;
            let elapsed = started.elapsed().as_nanos();
            assert_eq!(code, 0, "phase {phase}");
            if phase == "reopen" {
                assert_eq!(&data[..SCRIPT.len()], SCRIPT);
                let bytes = &data[SCRIPT.len()..];
                assert_eq!(bytes, db);
                fs::write(folder.join("readback.db"), bytes).unwrap();
            }
            assert!(!path.join("tmp").exists());
            println!(
                "WORKSPACE_RESULT {phase} {} {mounted} {elapsed}",
                std::process::id()
            );
            sample("live");
        })
        .await;
}

#[test]
fn new_processes_reopen_only_the_selected_upper() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let bytes = vec![0x5a; 8193];
    fs::write(dir.join("source.db"), &bytes).unwrap();
    for name in ["upper", "other"] {
        fs::create_dir(dir.join(name)).unwrap();
    }
    for phase in ["create", "control", "reopen", "reopen"] {
        let out = Command::new(env::current_exe().unwrap())
            .env_clear()
            .env("UNIFIED_WORKSPACE_DIR", dir)
            .env("UNIFIED_WORKSPACE_PHASE", phase)
            .env("RAYON_NUM_THREADS", "2")
            .args([
                "--ignored",
                "--exact",
                CHILD,
                "--test-threads=1",
                "--nocapture",
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"),
            "{phase}: {} {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    assert_eq!(fs::read(dir.join("readback.db")).unwrap(), bytes);
    assert_eq!(fs::read(dir.join("upper/workspace.py")).unwrap(), SCRIPT);
}

#[tokio::test]
async fn a_missing_upper_does_not_replace_the_previous_workspace() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let upper = tempfile::tempdir().unwrap();
            let mut machine = Machine::new();
            machine.set_root_upper_host_dir(upper.path()).await.unwrap();
            assert!(
                machine
                    .set_root_upper_host_dir(&upper.path().join("missing"))
                    .await
                    .is_err()
            );
            let root_path = machine.vfs().root();
            write(root_path.dentry.node(), b"unchanged", b"yes").await;
            assert_eq!(fs::read(upper.path().join("unchanged")).unwrap(), b"yes");
        })
        .await;
}
