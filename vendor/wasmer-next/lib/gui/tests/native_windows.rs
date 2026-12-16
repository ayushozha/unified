//! The test programs that need nobody at the keyboard, in real windows.
//!
//! A window system's loop wants the main thread, which the test harness
//! keeps for itself, so this file has a `main` of its own. It opens windows
//! on the screen, so it only runs when `WGUI_TEST_WINDOWS` is set
//! (`make test-windows`); the windows open behind whatever is in front.
//! Redraws are paced by the timer (unlike `NativeOptions::default()`); with
//! the `display-link` feature, set `WGUI_TEST_DISPLAY_LINK=1` to exercise
//! AppKit redraw pacing.
//!
//! What a program prints here must be what it prints on the headless window
//! system (`tests/expected`): that the two agree is the test.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use wasmer_gui::GuiCtx;
use wasmer_gui::cli::{RunOutput, run_wasix_main_capture};
use wasmer_gui::native::{CloseBehavior, GuiExit, GuiMainThread, NativeOptions, RedrawPacing};
#[cfg(feature = "surface")]
use wasmer_gui::{
    abi::enums::{ReducedMotion, Status},
    native::WinitSystem,
    surface::SurfaceTarget,
    system::{
        DisplayData, HostWindow, InstanceSink, SystemInfo, WindowAttributes, WindowSink,
        WindowSystem,
    },
};

#[cfg(feature = "surface")]
struct CheckedWindows {
    windows: WinitSystem,
    owner: std::thread::ThreadId,
    #[cfg(target_os = "macos")]
    retiring: std::sync::Mutex<Option<Arc<dyn HostWindow>>>,
}

#[cfg(all(feature = "surface", target_os = "macos"))]
struct SharedWindow(Arc<dyn HostWindow>);

#[cfg(all(feature = "surface", target_os = "macos"))]
impl HostWindow for SharedWindow {
    fn apply(&self, change: wasmer_gui::system::WindowChange) {
        self.0.apply(change);
    }

    fn surface_selector(&self) -> String {
        self.0.surface_selector()
    }
}

#[cfg(feature = "surface")]
impl WindowSystem for CheckedWindows {
    fn info(&self) -> SystemInfo {
        self.windows.info()
    }

    fn now(&self) -> u64 {
        self.windows.now()
    }

    fn displays(&self) -> Vec<DisplayData> {
        self.windows.displays()
    }

    fn reduced_motion(&self) -> ReducedMotion {
        self.windows.reduced_motion()
    }

    fn attach(&self, instance: InstanceSink) {
        self.windows.attach(instance);
    }

    fn create_window(
        &self,
        attributes: WindowAttributes,
        sink: WindowSink,
    ) -> Result<Box<dyn HostWindow>, Status> {
        #[cfg(not(target_os = "macos"))]
        let window = self.windows.create_window(attributes, sink)?;
        // window_smoke closes a resized window and then opens a hidden
        // one. Keep the host handle across the two guest lifetimes.
        #[cfg(target_os = "macos")]
        let window: Box<dyn HostWindow> = if attributes.title == "wasmer-gui smoke test" {
            let mut retiring = self.retiring.lock().unwrap();
            if let Some(old) = retiring.take() {
                let selector = old.surface_selector();
                let new = self.windows.rebind_window(old.as_ref(), attributes, sink)?;
                assert_ne!(selector, new.surface_selector());
                assert!(self.windows.surfaces(None).open(&selector).is_none());
                // The old key's destroy must not hide or remove the replacement.
                drop(old);
                new
            } else {
                let first: Arc<dyn HostWindow> =
                    self.windows.create_window(attributes, sink)?.into();
                *retiring = Some(Arc::clone(&first));
                Box::new(SharedWindow(first))
            }
        } else {
            self.windows.create_window(attributes, sink)?
        };
        let Some(SurfaceTarget::Window(target)) =
            self.windows.surfaces(None).open(&window.surface_selector())
        else {
            panic!("the new window should open through its surface selector");
        };
        let (width, height) = target.size();
        assert!(width > 0 && height > 0, "the target should report its size");
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        let surface = Arc::clone(&target);
        target.run_on_owner_thread(Box::new(move || {
            let handle_is_valid =
                surface.window_handle().is_ok() && surface.display_handle().is_ok();
            send.send((std::thread::current().id(), handle_is_valid))
                .unwrap();
        }));
        assert_eq!(receive.try_recv(), Ok((self.owner, true)));
        Ok(window)
    }
}

/// The programs that drive themselves.
const PROGRAMS: &[&str] = &[
    "window_smoke",
    "threads",
    "newer",
    "misuse",
    // Draws without a GPU, which a build without the `pixels` feature cannot
    // show: there the program says so, and that is not what is expected.
    #[cfg(feature = "pixels")]
    "pixels",
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests")
}

struct Ran {
    name: String,
    expected: String,
    output: anyhow::Result<RunOutput>,
}

fn run_all(ctx: GuiCtx) -> Vec<Ran> {
    PROGRAMS
        .iter()
        .map(|name| {
            let wasm = root().join("programs/out").join(format!("{name}.wasm"));
            // A scope each, as an embedder that runs several programs does.
            let scope = ctx.scope();
            Ran {
                name: (*name).to_owned(),
                expected: std::fs::read_to_string(
                    root().join("expected").join(format!("{name}.txt")),
                )
                .expect("the expected output"),
                output: run_wasix_main_capture(scope.extension(), &wasm, &[], false),
            }
        })
        .collect()
}

fn main() -> ExitCode {
    if std::env::var_os("WGUI_TEST_WINDOWS").is_none() {
        println!("skipped: set WGUI_TEST_WINDOWS=1 to open real windows");
        return ExitCode::SUCCESS;
    }
    let (main_thread, windows) = GuiMainThread::with_options(NativeOptions {
        close: CloseBehavior::RequestThenEnd(Duration::from_secs(2)),
        activate: false,
        redraw_pacing: if std::env::var_os("WGUI_TEST_DISPLAY_LINK").is_some() {
            RedrawPacing::Display
        } else {
            RedrawPacing::Timer
        },
    });
    #[cfg(all(feature = "surface", target_os = "macos"))]
    let bindings = {
        let bindings = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = Arc::clone(&bindings);
        let owner = std::thread::current().id();
        windows
            .set_window_hook(move |title, window| {
                assert_eq!(std::thread::current().id(), owner);
                if title == "wasmer-gui smoke test" {
                    seen.lock().unwrap().push(window.windowNumber());
                }
            })
            .unwrap();
        windows.prepare_event_loop();
        bindings
    };
    #[cfg(feature = "surface")]
    let windows = CheckedWindows {
        windows,
        owner: std::thread::current().id(),
        #[cfg(target_os = "macos")]
        retiring: std::sync::Mutex::default(),
    };
    let ctx = GuiCtx::builder().window_system(Arc::new(windows)).build();
    let results = match main_thread.run(move || run_all(ctx)) {
        Ok(GuiExit::Finished(results)) => results,
        Ok(GuiExit::Closed) => {
            eprintln!("a window was closed by hand; the run was abandoned");
            return ExitCode::FAILURE;
        }
        Err(error) => {
            eprintln!("the window system failed: {error:#}");
            return ExitCode::FAILURE;
        }
    };

    #[cfg(all(feature = "surface", target_os = "macos"))]
    {
        let bindings = bindings.lock().unwrap();
        assert_eq!(bindings.len(), 2);
        assert_eq!(bindings[0], bindings[1], "expected the same NSWindow");
    }
    let mut failed = false;
    for Ran {
        name,
        expected,
        output,
    } in results
    {
        match output {
            Ok(output) if output.exit_code == 0 && output.stdout == expected => {
                println!("ok      {name}");
            }
            Ok(output) => {
                failed = true;
                println!(
                    "FAILED  {name}: exit code {}\n--- printed\n{}--- instead of\n{expected}--- stderr\n{}",
                    output.exit_code, output.stdout, output.stderr
                );
            }
            Err(error) => {
                failed = true;
                println!("FAILED  {name}: {error:#}");
            }
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
