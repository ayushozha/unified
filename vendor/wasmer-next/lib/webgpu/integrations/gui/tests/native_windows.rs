//! Runs the surface guest in a real window. Use `make test-gui-windows`.

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use wasmer_gui::GuiCtx;
use wasmer_gui::cli::{Hooks, run_wasix_main_capture};
use wasmer_gui::native::{CloseBehavior, GuiExit, GuiMainThread, NativeOptions, RedrawPacing};
use wasmer_webgpu::WebGpuCtx;

const DRAWN: &str = "drawing on the window\npresented 3 frames\ndone\n";
const RETAINED: &str = "committed retained color and texture layers\n";
/// With `WEBGPU_TEST_FRAMES_TOLD`: Dawn on macOS says what became of every
/// frame, and no other host of any.
const TOLD: &str = if cfg!(all(target_os = "macos", feature = "dawn")) {
    "drawing on the window\npresented 3 frames\ntold what became of 3 frames\ndone\n"
} else {
    "drawing on the window\npresented 3 frames\ntold what became of 0 frames\ndone\n"
};

fn main() -> ExitCode {
    if std::env::var_os("WGUI_TEST_WINDOWS").is_none() {
        println!("skipped: set WGUI_TEST_WINDOWS=1 to open real windows");
        return ExitCode::SUCCESS;
    }
    let wasm = Path::new(env!("CARGO_MANIFEST_DIR")).join("out/surface.wasm");
    assert!(
        wasm.exists(),
        "{} is missing: build it with `make gui-programs`",
        wasm.display()
    );

    // The timer paces redraws, unlike `NativeOptions::default()`; with the
    // `display-link` feature, `WGUI_TEST_DISPLAY_LINK=1` has AppKit do it.
    let (main_thread, windows) = GuiMainThread::with_options(NativeOptions {
        close: CloseBehavior::RequestThenEnd(Duration::from_secs(2)),
        activate: false,
        redraw_pacing: if std::env::var_os("WGUI_TEST_DISPLAY_LINK").is_some() {
            RedrawPacing::Display
        } else {
            RedrawPacing::Timer
        },
    });

    let fallback_adapter = std::env::var_os("WEBGPU_TEST_FALLBACK_ADAPTER").is_some();
    // The retained presenter's layer is not one whose frames are followed
    // to the display.
    let frames_told = std::env::var_os("WEBGPU_TEST_FRAMES_TOLD").is_some();
    let retained = cfg!(target_os = "macos") && !fallback_adapter && !frames_told;
    let webgpu = WebGpuCtx::builder()
        .force_fallback_adapter(fallback_adapter)
        .renderer_retained_presentation(retained)
        .surface_provider(windows.surfaces(None))
        .build();
    let gui = GuiCtx::builder().window_system(Arc::new(windows)).build();
    let result = main_thread.run(move || {
        let scope = gui.scope();
        let hooks = Hooks::from(scope.extension()).with_instantiation_hook(webgpu.extension());
        let args = if retained {
            vec!["--retained".into()]
        } else if frames_told {
            vec!["--frames-told".into()]
        } else {
            Vec::new()
        };
        run_wasix_main_capture(hooks, &wasm, &args, false)
    });

    let prefix = if retained { RETAINED } else { "" };
    let drawn = if frames_told { TOLD } else { DRAWN };
    match result {
        Ok(GuiExit::Finished(Ok(output)))
            if output.exit_code == 0 && output.stdout.strip_prefix(prefix) == Some(drawn) =>
        {
            println!("ok gpu/surface");
            ExitCode::SUCCESS
        }
        Ok(GuiExit::Finished(Ok(output)))
            if output.exit_code == 0
                && output.stdout.starts_with(prefix)
                && output.stdout.contains("\nunseen: ") =>
        {
            println!("skipped gpu/surface: the window was covered or the screen was locked");
            ExitCode::SUCCESS
        }
        Ok(GuiExit::Finished(Ok(output))) => {
            eprintln!(
                "FAILED gpu/surface: exit code {}\n--- printed\n{}--- instead of\n{prefix}{drawn}--- stderr\n{}",
                output.exit_code, output.stdout, output.stderr
            );
            ExitCode::FAILURE
        }
        Ok(GuiExit::Closed) => {
            eprintln!("a window was closed by hand; the run was abandoned");
            ExitCode::FAILURE
        }
        Ok(GuiExit::Finished(Err(error))) | Err(error) => {
            eprintln!("FAILED gpu/surface: {error:#}");
            ExitCode::FAILURE
        }
    }
}
