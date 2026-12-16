#![cfg(target_os = "linux")]
//! Browser acceptance: headless Chromium loads a page, runs its script and prints the DOM
//! (`--dump-dom`) under the supervisor. Skipped unless a Chromium-based browser is installed
//! (`WLK_CHROME`, or `/opt/google/chrome/chrome`).
//!
//! The run stops at the DOM: the browser exits after printing it, but its crashpad handlers
//! wait on a socket that WLK keeps open (see the native TODO), so the supervisor would not
//! return by itself.

use std::{
    io::Read,
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const DOM_TIMEOUT: Duration = Duration::from_secs(180);

fn chrome() -> Option<PathBuf> {
    let path = std::env::var_os("WLK_CHROME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/opt/google/chrome/chrome"));
    path.exists().then_some(path)
}

fn unique_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("wlk-native-{label}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temporary directory");
    dir
}

#[test]
fn headless_chromium_runs_a_page_script_and_dumps_the_dom() {
    let Some(chrome) = chrome() else {
        eprintln!("skipping browser acceptance: no Chromium found (set WLK_CHROME)");
        return;
    };
    let dir = unique_dir("browser");
    let page = dir.join("page.html");
    std::fs::write(
        &page,
        "<html><body><p id=x>static</p>\
         <script>document.getElementById('x').textContent = 'from-' + 'script';</script>\
         </body></html>",
    )
    .expect("write page");
    let mut command = Command::new(env!("CARGO_BIN_EXE_wlk-native"));
    command
        .arg(&chrome)
        // A build that probes its time zone over the network otherwise does so first.
        .arg("--bw-timezone=Etc/UTC")
        .args([
            "--headless=new",
            "--no-sandbox",
            "--no-zygote",
            "--disable-gpu",
            "--no-first-run",
        ])
        .arg(format!("--user-data-dir={}", dir.join("profile").display()))
        .arg("--dump-dom")
        .arg(format!("file://{}", page.display()))
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command.spawn().expect("spawn wlk-native");
    let group = child.id() as libc::pid_t;
    let mut stdout = child.stdout.take().expect("piped stdout");
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut dom = Vec::new();
        let mut chunk = [0u8; 4096];
        while let Ok(read) = stdout.read(&mut chunk) {
            if read == 0 {
                break;
            }
            dom.extend_from_slice(&chunk[..read]);
            if dom.windows(7).any(|window| window == b"</html>") {
                break;
            }
        }
        let _ = sender.send(dom);
    });
    let started = Instant::now();
    let dom = receiver.recv_timeout(DOM_TIMEOUT);
    // SAFETY: a negative PID addresses the process group started above.
    unsafe { libc::kill(-group, libc::SIGKILL) };
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
    let dom = dom.unwrap_or_else(|_| panic!("no DOM within {DOM_TIMEOUT:?}"));
    let dom = String::from_utf8_lossy(&dom);
    assert!(
        dom.contains("<p id=\"x\">from-script</p>"),
        "the page script did not run: {dom}"
    );
    eprintln!("DOM after {:?}", started.elapsed());
}
