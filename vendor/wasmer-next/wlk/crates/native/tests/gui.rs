#![cfg(target_os = "linux")]
//! Wayland acceptance: a guest wl_shm client draws into a native Wayland server through a host
//! socket and a host memfd pool. Skipped without `pkg-config` and the Wayland libraries.
//!
//! Headed browser acceptance: Chromium under the supervisor draws a page into a headless weston
//! (pixman renderer), whose screenshot must show the page's colour. It takes about a minute and
//! starts a browser, so it runs only with `WLK_GUI_TESTS=1`. It is also skipped without weston
//! and `weston-screenshooter` (`WLK_WESTON` names weston, else `PATH`), Chromium (`WLK_CHROME`,
//! else `/opt/google/chrome/chrome`) or `python3`, which checks the screenshot's pixels.

use std::{
    io::{BufRead, BufReader},
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

const BUILD_TIMEOUT: Duration = Duration::from_secs(60);
const RUN_TIMEOUT: Duration = Duration::from_secs(30);

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn bounded(mut command: Command, timeout: Duration) -> Output {
    command
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = command.spawn().expect("spawn bounded command");
    let group = child.id() as libc::pid_t;
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(child.wait_with_output());
    });
    match receiver.recv_timeout(timeout) {
        Ok(output) => output.expect("wait for command"),
        Err(_) => {
            // SAFETY: a negative PID addresses the process group started above.
            unsafe { libc::kill(-group, libc::SIGKILL) };
            panic!("command exceeded {timeout:?}: {command:?}");
        }
    }
}

fn wayland_available() -> bool {
    Command::new("pkg-config")
        .args(["--exists", "wayland-client", "wayland-server"])
        .status()
        .is_ok_and(|status| status.success())
}

fn build() -> PathBuf {
    let out = fixtures_dir().join("wayland");
    let mut command = Command::new("bash");
    command
        .arg(fixtures_dir().join("build-wayland.sh"))
        .env("WAYLAND_OUT", &out);
    let output = bounded(command, BUILD_TIMEOUT);
    assert!(
        output.status.success(),
        "Wayland fixture build failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    out
}

/// A short private runtime directory: Wayland socket paths must fit `sun_path`.
struct RuntimeDir(PathBuf);

impl RuntimeDir {
    /// A new directory under `/tmp` (short, for `sun_path`), unique per process and call.
    fn new(label: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.subsec_nanos());
        let path = PathBuf::from(format!(
            "/tmp/wlk-{label}-{}-{next}-{nanos:x}",
            std::process::id()
        ));
        // create_dir fails on an existing path, so no other run's directory is reused.
        std::fs::create_dir(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        Self(path)
    }
}

impl Drop for RuntimeDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn line_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|line| line.strip_prefix(key))
}

#[test]
fn wl_shm_client_draws_into_a_native_wayland_server() {
    if !wayland_available() {
        eprintln!("skipping Wayland acceptance: pkg-config has no wayland-client/server");
        return;
    }
    let fixtures = build();
    let runtime = RuntimeDir::new("wl");

    let mut server = Command::new(fixtures.join("wl_server"))
        .env("XDG_RUNTIME_DIR", &runtime.0)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("spawn the native Wayland server");
    let mut server_out = BufReader::new(server.stdout.take().unwrap());
    let mut socket_line = String::new();
    server_out.read_line(&mut socket_line).unwrap();
    let display = socket_line
        .trim()
        .strip_prefix("socket=")
        .expect("the server names its socket")
        .to_owned();

    let mut client = Command::new(env!("CARGO_BIN_EXE_wlk-native"));
    client
        .arg(fixtures.join("wl_shm_client"))
        .env("XDG_RUNTIME_DIR", &runtime.0)
        .env("WAYLAND_DISPLAY", &display);
    let output = bounded(client, RUN_TIMEOUT);
    let mut rest = String::new();
    for line in server_out.lines() {
        rest.push_str(&line.unwrap());
        rest.push('\n');
    }
    let _ = server.wait();

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "client status {}\n{stdout}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(line_value(&stdout, "globals="), Some("1"));
    let client_sum = line_value(&stdout, "client-checksum=").expect("client checksum");
    let server_sum = line_value(&rest, "server-checksum=").expect("server checksum");
    assert_eq!(server_sum, client_sum, "the server read other pixels");
}

/// `name` next to `beside` (an unpacked weston), else on `PATH`.
fn program(name: &str, beside: Option<&std::path::Path>) -> Option<PathBuf> {
    if let Some(sibling) = beside
        .and_then(|path| path.parent())
        .map(|dir| dir.join(name))
        && sibling.exists()
    {
        return Some(sibling);
    }
    std::env::var_os("PATH")?
        .to_str()?
        .split(':')
        .map(|dir| PathBuf::from(dir).join(name))
        .find(|path| path.exists())
}

/// Kills its process group when dropped, so a failed assertion leaves nothing running.
struct Group(std::process::Child);

impl Drop for Group {
    fn drop(&mut self) {
        // SAFETY: a negative PID addresses the process group the child leads.
        unsafe { libc::kill(-(self.0.id() as libc::pid_t), libc::SIGKILL) };
        let _ = self.0.wait();
    }
}

/// The fraction of `png`'s pixels that are exactly `rgb`.
fn colour_fraction(png: &std::path::Path, rgb: [u8; 3]) -> f64 {
    let output = Command::new("python3")
        .arg("-I")
        .arg(fixtures_dir().join("png_fraction.py"))
        .arg(png)
        .args(rgb.map(|value| value.to_string()))
        .output()
        .expect("run the PNG check");
    assert!(
        output.status.success(),
        "PNG check failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .expect("a fraction")
}

#[test]
fn headed_chromium_draws_a_page_into_headless_weston() {
    const DRAW_TIMEOUT: Duration = Duration::from_secs(240);
    if std::env::var_os("WLK_GUI_TESTS").is_none_or(|value| value != "1") {
        eprintln!("skipping headed browser acceptance: set WLK_GUI_TESTS=1 to run it");
        return;
    }
    let weston = std::env::var_os("WLK_WESTON")
        .map(PathBuf::from)
        .or_else(|| program("weston", None));
    let screenshooter = program("weston-screenshooter", weston.as_deref());
    let chrome = std::env::var_os("WLK_CHROME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/opt/google/chrome/chrome"));
    let python = program("python3", None);
    let (Some(weston), Some(screenshooter), true, Some(_)) =
        (weston, screenshooter, chrome.exists(), python)
    else {
        eprintln!(
            "skipping headed browser acceptance: needs weston, weston-screenshooter, Chromium and python3"
        );
        return;
    };
    let runtime = RuntimeDir::new("browser");
    let config = runtime.0.join("weston.ini");
    std::fs::write(
        &config,
        "[core]\nshell=kiosk-shell.so\n[input-method]\npath=/bin/true\n",
    )
    .unwrap();
    let display = "wayland-wlk";
    let mut compositor = Command::new(&weston);
    compositor
        .arg(format!("--config={}", config.display()))
        .args([
            "--backend=headless",
            "--renderer=pixman",
            "--width=640",
            "--height=480",
            "--idle-time=0",
            // weston-screenshooter needs the debug protocol.
            "--debug",
        ])
        .arg(format!("--socket={display}"))
        .env("XDG_RUNTIME_DIR", &runtime.0)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let _compositor = Group(compositor.spawn().expect("spawn weston"));
    let started = std::time::Instant::now();
    while !runtime.0.join(display).exists() {
        assert!(
            started.elapsed() < RUN_TIMEOUT,
            "weston did not create its socket"
        );
        thread::sleep(Duration::from_millis(100));
    }

    let mut browser = Command::new(env!("CARGO_BIN_EXE_wlk-native"));
    browser
        .arg(&chrome)
        // A build that probes its time zone over the network otherwise does so first.
        .arg("--bw-timezone=Etc/UTC")
        .args([
            "--ozone-platform=wayland",
            "--no-sandbox",
            "--no-zygote",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-component-update",
            "--disable-sync",
            "--disable-extensions",
            "--kiosk",
        ])
        .arg(format!(
            "--user-data-dir={}",
            runtime.0.join("profile").display()
        ))
        .arg("data:text/html,<body style='margin:0;background:rgb(255,0,0)'></body>")
        .env("XDG_RUNTIME_DIR", &runtime.0)
        .env("WAYLAND_DISPLAY", display)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let _browser = Group(browser.spawn().expect("spawn wlk-native"));

    // Screenshots until the page's red covers most of the output.
    let shots = runtime.0.join("shots");
    std::fs::create_dir_all(&shots).unwrap();
    let mut best = 0.0;
    while started.elapsed() < DRAW_TIMEOUT {
        thread::sleep(Duration::from_secs(3));
        for old in std::fs::read_dir(&shots).unwrap() {
            let _ = std::fs::remove_file(old.unwrap().path());
        }
        let mut shoot = Command::new(&screenshooter);
        shoot
            .current_dir(&shots)
            .env("XDG_RUNTIME_DIR", &runtime.0)
            .env("WAYLAND_DISPLAY", display);
        if !bounded(shoot, RUN_TIMEOUT).status.success() {
            continue;
        }
        let Some(png) = std::fs::read_dir(&shots)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.extension().is_some_and(|ext| ext == "png"))
        else {
            continue;
        };
        best = colour_fraction(&png, [255, 0, 0]);
        if best > 0.5 {
            eprintln!("page drawn after {:?}", started.elapsed());
            return;
        }
    }
    panic!("the page never covered the output: best red fraction {best}");
}
