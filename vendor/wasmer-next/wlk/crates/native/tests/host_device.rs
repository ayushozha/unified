#![cfg(target_os = "linux")]
//! The native copies of a passed-through host device's descriptors (their twins, see
//! `device.rs`) follow the WLK descriptors: `dup2` and `close_range` close them, the one kept is
//! close-on-exec, and a forked child uses its inherited copy without planting another. The
//! guest cannot see its native descriptors, so the test reads the tracee's host `/proc`.
//! `/dev/zero`, allowed with `--host-device`, stands in for a GPU render node.

use std::{
    io::{BufRead, BufReader},
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const BUILD_TIMEOUT: Duration = Duration::from_secs(45);
const STAGE_TIMEOUT: Duration = Duration::from_secs(30);

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn build_fixture(name: &str) -> Option<PathBuf> {
    let compiler = std::env::var_os("DYNAMIC_GLIBC_CC").unwrap_or_else(|| "gcc".into());
    if Command::new(&compiler).arg("--version").output().is_err() {
        return None;
    }
    // Each test builds its own fixture, also under a shared test process.
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("dynamic-libs-{}", std::process::id()))
        .join(name);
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
    Some(out.join("bin").join(name))
}

/// The native tracee: the supervisor's first child.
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

/// The tracee's native descriptors that are `/dev/zero`, with whether each is close-on-exec.
fn device_twins(tracee: libc::pid_t) -> Vec<(i32, bool)> {
    let mut twins = Vec::new();
    for entry in std::fs::read_dir(format!("/proc/{tracee}/fd")).unwrap() {
        let entry = entry.unwrap();
        if std::fs::read_link(entry.path())
            .is_ok_and(|link| link == std::path::Path::new("/dev/zero"))
        {
            let fd: i32 = entry.file_name().to_str().unwrap().parse().unwrap();
            let info = std::fs::read_to_string(format!("/proc/{tracee}/fdinfo/{fd}")).unwrap();
            let flags = info
                .lines()
                .find_map(|line| line.strip_prefix("flags:"))
                .map(|flags| u32::from_str_radix(flags.trim(), 8).unwrap())
                .unwrap();
            twins.push((fd, flags & libc::O_CLOEXEC as u32 != 0));
        }
    }
    twins.sort_unstable();
    twins
}

#[test]
fn device_twins_follow_their_wlk_descriptors() {
    let Some(program) = build_fixture("host_twins") else {
        eprintln!("skipping host device fixture: no gcc found");
        return;
    };
    let trace = std::env::temp_dir().join(format!("wlk-host-twins-{}.trace", std::process::id()));
    let mut command = Command::new(env!("CARGO_BIN_EXE_wlk-native"));
    command
        .args(["--trace", "--host-device", "/dev/zero"])
        .arg(&program)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(std::fs::File::create(&trace).unwrap());
    // A supervisor started with a low soft descriptor limit, as shells usually set.
    // SAFETY: getrlimit and setrlimit are async-signal-safe and touch no shared state.
    unsafe {
        command.pre_exec(|| {
            let mut nofile: libc::rlimit = std::mem::zeroed();
            libc::getrlimit(libc::RLIMIT_NOFILE, &mut nofile);
            nofile.rlim_cur = nofile.rlim_max.min(1024);
            libc::setrlimit(libc::RLIMIT_NOFILE, &nofile);
            Ok(())
        });
    }
    let mut child = command.spawn().expect("spawn wlk-native");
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
    loop {
        let line = lines.recv_timeout(STAGE_TIMEOUT).unwrap_or_else(|_| {
            // SAFETY: a negative PID addresses the process group started above.
            unsafe { libc::kill(-(supervisor as libc::pid_t), libc::SIGKILL) };
            panic!("no ready line; output so far: {output:?}")
        });
        let done = line == "ready";
        output.push(line);
        if done {
            break;
        }
    }
    let tracee = tracee_of(supervisor);
    let twins = device_twins(tracee);
    // The native soft descriptor limit is the hard one, so twins fit at high numbers.
    let limits = std::fs::read_to_string(format!("/proc/{tracee}/limits")).unwrap();
    let open_files: Vec<String> = limits
        .lines()
        .find(|line| line.starts_with("Max open files"))
        .unwrap()
        .split_whitespace()
        .skip(3)
        .take(2)
        .map(str::to_owned)
        .collect();
    // SAFETY: a negative PID addresses the process group started above.
    unsafe { libc::kill(-(supervisor as libc::pid_t), libc::SIGKILL) };
    let _ = child.wait();
    let trace_text = std::fs::read_to_string(&trace).unwrap();
    let _ = std::fs::remove_file(&trace);

    assert_eq!(output[..2], ["dup2=1", "close-range=1 0"], "{output:?}");
    assert_eq!(open_files[0], open_files[1], "soft and hard: {limits}");
    let kept: i32 = output[2].strip_prefix("kept=").unwrap().parse().unwrap();
    assert_eq!(
        twins,
        [(kept, true)],
        "only the kept descriptor has a twin, close-on-exec"
    );
    // The first two ioctls planted twins; the child's ran on its inherited copy.
    let planted = trace_text.matches("host device call 16 -> Restart").count();
    assert_eq!(planted, 2, "{trace_text}");
}

/// Signals sent to the tracee from outside while it plants twin after twin: one that
/// interrupts a plant leaves the guest's `ioctl` to run again after the handler, rather than
/// failing it or stalling the supervisor until the plant times out.
#[test]
fn signals_racing_plants_neither_fail_the_call_nor_get_lost() {
    let Some(program) = build_fixture("host_device_signals") else {
        eprintln!("skipping host device fixture: no gcc found");
        return;
    };
    let trace = std::env::temp_dir().join(format!("wlk-host-signals-{}.trace", std::process::id()));
    let mut child = Command::new(env!("CARGO_BIN_EXE_wlk-native"))
        .args(["--trace", "--host-device", "/dev/zero"])
        .arg(&program)
        .args(["/dev/zero", "500"])
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(std::fs::File::create(&trace).unwrap())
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
    let kill_all = || {
        // SAFETY: a negative PID addresses the process group started above.
        unsafe { libc::kill(-(supervisor as libc::pid_t), libc::SIGKILL) };
    };
    if lines.recv_timeout(STAGE_TIMEOUT).as_deref() != Ok("ready") {
        kill_all();
        panic!("no ready line");
    }
    let tracee = tracee_of(supervisor);
    let started = Instant::now();
    let done = loop {
        if let Ok(line) = lines.try_recv() {
            break line;
        }
        if started.elapsed() > STAGE_TIMEOUT {
            kill_all();
            panic!("the plants did not finish within {STAGE_TIMEOUT:?}");
        }
        // SAFETY: signalling the tracee, which this test's process group holds.
        unsafe { libc::kill(tracee, libc::SIGUSR1) };
        thread::sleep(Duration::from_millis(2));
    };
    let elapsed = started.elapsed();
    let _ = child.wait();
    let trace_text = std::fs::read_to_string(&trace).unwrap();
    let _ = std::fs::remove_file(&trace);
    let interrupted = trace_text
        .lines()
        .filter(|line| {
            line.contains("host device call 16 -> Signal")
                || line.contains("host device call 16 -> Restart")
        })
        .count()
        .saturating_sub(500);
    eprintln!("{done} in {elapsed:?}; {interrupted} plants abandoned for a signal");
    let fields: Vec<i64> = done
        .strip_prefix("done ")
        .unwrap_or_else(|| panic!("unexpected line {done}"))
        .split(' ')
        .map(|field| field.split_once('=').unwrap().1.parse().unwrap())
        .collect();
    assert_eq!(fields[0], 0, "ioctls failed: {done}");
    assert!(fields[1] > 0, "no signal was handled: {done}");
    assert!(interrupted > 0, "no signal raced a plant");
}
