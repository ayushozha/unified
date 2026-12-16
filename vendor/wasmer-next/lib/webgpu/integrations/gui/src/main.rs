//! Runs a WASIX module with both GUI and WebGPU imports.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use wasmer_gui::GuiCtx;
use wasmer_gui::cli::{Hooks, run_wasix_main};
use wasmer_gui::headless::HeadlessSystem;
use wasmer_webgpu::WebGpuCtx;

const USAGE: &str = "usage: gui_wasmer [--window [--inactive]] [--webgpu] <module.wasm> [args...]";

struct Options {
    wasm: PathBuf,
    args: Vec<String>,
    #[cfg_attr(not(feature = "winit"), allow(dead_code))]
    window: bool,
    #[cfg_attr(not(feature = "winit"), allow(dead_code))]
    inactive: bool,
}

fn parse() -> Result<Options, &'static str> {
    let mut args = std::env::args().skip(1);
    let mut window = false;
    let mut inactive = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--headless" => window = false,
            "--window" if cfg!(feature = "winit") => window = true,
            "--window" => return Err("gui_wasmer needs the `winit` feature for native windows"),
            "--inactive" => inactive = true,
            // Existing invocations specify this flag. This runner always provides WebGPU.
            "--webgpu" => {}
            "-h" | "--help" => return Err(USAGE),
            _ => {
                return Ok(Options {
                    wasm: PathBuf::from(arg),
                    args: args.collect(),
                    window,
                    inactive,
                });
            }
        }
    }
    Err(USAGE)
}

#[cfg(feature = "winit")]
fn run_in_windows(options: Options) -> anyhow::Result<i32> {
    use std::time::Duration;
    use wasmer_gui::native::{CloseBehavior, GuiExit, GuiMainThread, NativeOptions};

    let (main_thread, windows) = GuiMainThread::with_options(NativeOptions {
        close: CloseBehavior::RequestThenEnd(Duration::from_secs(2)),
        activate: !options.inactive,
        ..NativeOptions::default()
    });
    let webgpu = WebGpuCtx::builder()
        .surface_provider(windows.surfaces(None))
        .build();
    let gui = GuiCtx::builder().window_system(Arc::new(windows)).build();
    let hooks = Hooks::from(gui.extension()).with_instantiation_hook(webgpu.extension());
    match main_thread.run(move || run_wasix_main(hooks, &options.wasm, &options.args))? {
        GuiExit::Finished(code) => code,
        GuiExit::Closed => {
            gui.runtime_control().terminate_all();
            webgpu.runtime_control().terminate_all();
            Ok(0)
        }
    }
}

fn run(options: Options) -> anyhow::Result<i32> {
    #[cfg(feature = "winit")]
    if options.window {
        return run_in_windows(options);
    }
    let windows = HeadlessSystem::default();
    let webgpu = WebGpuCtx::builder()
        .surface_provider(windows.surfaces(None))
        .build();
    let gui = GuiCtx::builder().window_system(Arc::new(windows)).build();
    let hooks = Hooks::from(gui.extension()).with_instantiation_hook(webgpu.extension());
    run_wasix_main(hooks, &options.wasm, &options.args)
}

fn main() -> ExitCode {
    let options = match parse() {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    match run(options) {
        Ok(code) => ExitCode::from(code.clamp(0, 255) as u8),
        Err(error) => {
            eprintln!("gui_wasmer: {error:#}");
            ExitCode::FAILURE
        }
    }
}
