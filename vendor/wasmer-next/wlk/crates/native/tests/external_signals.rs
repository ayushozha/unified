#![cfg(target_os = "linux")]
//! Signals from outside the supervisor reach a guest task while it waits in a WLK call: those
//! the supervisor receives (a host `kill`, a terminal's keys), and those sent to the native
//! task, which Linux holds while ptrace keeps it stopped.

use std::{
    io::{BufRead, BufReader},
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

const BUILD_TIMEOUT: Duration = Duration::from_secs(45);
const STAGE_TIMEOUT: Duration = Duration::from_secs(20);

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn build_fixture() -> Option<PathBuf> {
    let compiler = std::env::var_os("DYNAMIC_GLIBC_CC").unwrap_or_else(|| "gcc".into());
    if Command::new(&compiler).arg("--version").output().is_err() {
        return None;
    }
    // A directory of its own, as other test binaries build the shared one concurrently.
    let out = fixtures_dir().join("dynamic-libs/glibc-external-signals");
    let mut build = Command::new("bash")
        .arg(fixtures_dir().join("build-dynamic.sh"))
        .env("DYNAMIC_OUT", &out)
        .env("DYNAMIC_CC", &compiler)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn fixture build");
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(build.wait());
    });
    let status = receiver
        .recv_timeout(BUILD_TIMEOUT)
        .expect("fixture build timed out")
        .expect("wait for fixture build");
    assert!(status.success(), "dynamic fixture build failed");
    Some(out.join("bin/external_signal"))
}

/// The native tracee: the supervisor's only child.
fn tracee_of(supervisor: u32) -> libc::pid_t {
    let children =
        std::fs::read_to_string(format!("/proc/{supervisor}/task/{supervisor}/children"))
            .expect("read the supervisor's children");
    children
        .split_whitespace()
        .next()
        .and_then(|pid| pid.parse().ok())
        .expect("the supervisor has a tracee")
}

fn signal(pid: libc::pid_t, signal: i32) {
    // SAFETY: plain kill of a process this test started.
    assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
}

#[test]
fn external_signals_interrupt_a_guest_parked_in_a_wlk_call() {
    let Some(program) = build_fixture() else {
        eprintln!("skipping external signal fixture: no gcc found");
        return;
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_wlk-native"))
        .arg(&program)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("spawn wlk-native");
    let supervisor = child.id();
    let stdout = child.stdout.take().unwrap();
    let (sender, lines) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if sender.send(line.unwrap()).is_err() {
                return;
            }
        }
    });
    let mut output = Vec::new();
    let mut stage = |name: &str| loop {
        let line = lines.recv_timeout(STAGE_TIMEOUT).unwrap_or_else(|_| {
            // SAFETY: a negative PID addresses the process group started above.
            unsafe { libc::kill(-(supervisor as libc::pid_t), libc::SIGKILL) };
            panic!("no {name} line; output so far: {output:?}")
        });
        let done = line == name;
        output.push(line);
        if done {
            // Let the guest enter its WLK wait.
            thread::sleep(Duration::from_millis(200));
            return;
        }
    };

    stage("ready-term");
    signal(supervisor as libc::pid_t, libc::SIGTERM);
    stage("ready-int");
    signal(supervisor as libc::pid_t, libc::SIGINT);
    stage("ready-usr1");
    let tracee = tracee_of(supervisor);
    signal(tracee, libc::SIGUSR1);
    stage("ready-rt");
    signal(tracee, libc::SIGRTMIN());
    stage("child-ready");
    // The root exits once its child is ready; the child is the guest that remains.
    thread::sleep(Duration::from_millis(300));
    signal(supervisor as libc::pid_t, libc::SIGTERM);
    let (sender, waited) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(child.wait());
    });
    let Ok(status) = waited.recv_timeout(STAGE_TIMEOUT) else {
        // SAFETY: a negative PID addresses the process group started above.
        unsafe { libc::kill(-(supervisor as libc::pid_t), libc::SIGKILL) };
        panic!("wlk-native did not exit; output {output:?}");
    };
    let status = status.expect("wait for wlk-native");
    while let Ok(line) = lines.recv_timeout(Duration::from_secs(1)) {
        output.push(line);
    }
    assert!(status.success(), "status {status}, output {output:?}");
    assert_eq!(
        output,
        [
            "ready-term",
            "term-read-eintr=1 handled=1",
            "ready-int",
            "int-pause-eintr=1 handled=1",
            "ready-usr1",
            "usr1-read-eintr=1 handled=1",
            "ready-rt",
            "rt-read-eintr=1 handled=1",
            "child-ready",
            "child-term=1",
        ]
    );
}
