#![cfg(target_os = "linux")]
//! Acceptance runs of common host programs under the default host root. Each test is skipped
//! when its program is not installed.

use std::{
    ffi::OsStr,
    fs,
    io::{Read, Write},
    net::TcpListener,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

const RUN_TIMEOUT: Duration = Duration::from_secs(60);
static TEMP_ID: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" {
    fn kill(pid: libc::pid_t, sig: libc::c_int) -> libc::c_int;
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "wlk-native-host-{label}-{}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temporary directory");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn host_program(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
        .and_then(|found| fs::canonicalize(found).ok())
}

fn run(program: &Path, args: &[&str], cwd: Option<&Path>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_wlk-native"));
    command.arg(program).args(args);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    command
        .process_group(0)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let child = command.spawn().expect("spawn wlk-native");
    let group = child.id() as libc::pid_t;
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(child.wait_with_output());
    });
    match receiver.recv_timeout(RUN_TIMEOUT) {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => panic!("wait for wlk-native: {error}"),
        Err(_) => {
            // SAFETY: a negative PID addresses the process group started above.
            unsafe {
                let _ = kill(-group, 9);
            }
            panic!("{} {args:?} exceeded {RUN_TIMEOUT:?}", program.display());
        }
    }
}

fn assert_output(output: &Output, expected: &str) {
    assert!(
        output.status.success(),
        "status {}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
}

macro_rules! require {
    ($name:literal) => {
        match host_program($name) {
            Some(path) => path,
            None => {
                eprintln!("skipping: {} is not installed", $name);
                return;
            }
        }
    };
}

#[test]
fn dash_runs_redirections_pipelines_and_external_commands() {
    let dash = require!("dash");
    let dir = TempDir::new("dash");
    let script = "echo one > f; echo two >> f; cat f | tr a-z A-Z; x=$(wc -l < f); \
                  echo lines=$x; ls missing 2>/dev/null; echo rc=$?";
    let output = run(&dash, &["-c", script], Some(dir.path()));
    assert_output(&output, "ONE\nTWO\nlines=2\nrc=2\n");
}

#[test]
fn python_runs_threads_subprocesses_and_selectors() {
    let python = require!("python3");
    let script = r#"
import os, queue, selectors, subprocess, threading
q = queue.Queue()
threads = [threading.Thread(target=q.put, args=(i,)) for i in range(4)]
[t.start() for t in threads]
[t.join() for t in threads]
print(sorted(q.get() for _ in range(4)))
try:
    q.get(timeout=0.05)
except queue.Empty:
    print("timed-out")
print(subprocess.run(["echo", "child"], capture_output=True).stdout.decode().strip())
print(subprocess.run("exit 3", shell=True).returncode)
r, w = os.pipe()
os.write(w, b"x")
s = selectors.DefaultSelector()
s.register(r, selectors.EVENT_READ)
print(type(s).__name__, len(s.select(1)))
print(os.cpu_count() > 0)
"#;
    let output = run(&python, &["-c", script], None);
    assert_output(
        &output,
        "[0, 1, 2, 3]\ntimed-out\nchild\n3\nEpollSelector 1\nTrue\n",
    );
}

#[test]
fn curl_fetches_from_a_host_listener_through_the_gateway() {
    let curl = require!("curl");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0u8; 1024];
        let _ = stream.read(&mut request);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nhello\n")
            .unwrap();
    });
    let url = format!("http://10.0.2.2:{port}/");
    let output = run(&curl, &["-s", &url], None);
    server.join().unwrap();
    assert_output(&output, "hello\n");
}

#[test]
fn node_runs_a_script_with_timers_filesystem_callbacks_and_a_child_process() {
    let node = require!("node");
    let script = "console.log('sum', 1 + 1); \
                  setTimeout(() => console.log('timer'), 20); \
                  require('fs').readdir('/', (e, f) => console.log('readdir', e, f.length > 0)); \
                  require('child_process').exec('echo child', (e, o) => console.log(e, o.trim()));";
    let output = run(&node, &["-e", script], None);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // The timer and the thread-pool callback may complete in either order.
    let mut lines: Vec<_> = std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .collect();
    lines.sort_unstable();
    assert_eq!(lines, ["null child", "readdir null true", "sum 2", "timer"]);
}

#[test]
fn tar_creates_a_gzip_archive_through_a_child_compressor() {
    let tar = require!("tar");
    let dir = TempDir::new("tar");
    fs::create_dir(dir.path().join("d")).unwrap();
    fs::write(dir.path().join("d/a.txt"), b"hello\n").unwrap();
    let output = run(&tar, &["-czf", "out.tgz", "d"], Some(dir.path()));
    assert_output(&output, "");
    let listing = Command::new("tar")
        .args([OsStr::new("-tzf"), dir.path().join("out.tgz").as_os_str()])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&listing.stdout), "d/\nd/a.txt\n");
}
