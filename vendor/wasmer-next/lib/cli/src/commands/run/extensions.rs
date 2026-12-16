//! The extensions a run gives its guests besides WASIX: the wasm C API, and the experimental
//! host APIs it enables (windows, the GPU, audio and video, N-API).

use std::sync::{Arc, atomic::Ordering};

use wasmer_sdk as sdk;

use super::Run;

/// What the names of N-API's import modules start with: `napi` and
/// `napi_extension_wasmer_v0`.
pub(super) const NAPI_NAMESPACE: &str = "napi";

impl Run {
    /// Decides whether the run gives its guests N-API: `--experimental-napi` asks for it,
    /// and so does a program that imports it (`imported`). A run that needs neither goes
    /// without, because a command with N-API has engines, a module cache and guest stacks
    /// of its own.
    pub(super) fn give_napi(&self, imported: bool) {
        self.napi
            .store(self.experimental_napi || imported, Ordering::Relaxed);
    }

    /// Gives `sandbox` the run's extensions, for every instance of its programs: the host
    /// APIs' the run enables, which its commands share, and the ones made for each command.
    pub(super) fn extend(&self, mut sandbox: sdk::SandboxBuilder) -> sdk::SandboxBuilder {
        for extension in self.extensions() {
            sandbox = sandbox.extension(extension);
        }
        // Guests that import the wasm C API (`wasm_c_api_v0`) have their command compile
        // the modules they hand it.
        sandbox = sandbox
            .extension_per_command(wasmer_c_api_imports_extension::WasmCapiExtension::for_command);
        // Each command has an N-API context of its own: its budget, and its JavaScript,
        // which a kill stops.
        #[cfg(feature = "napi-v8")]
        if self.napi.load(Ordering::Relaxed) {
            sandbox = sandbox.extension_per_command(|scope| {
                wasmer_napi::NapiExtension::for_command(wasmer_napi::NapiCtx::default(), scope)
            });
        }
        sandbox
    }

    /// The extensions of a plain module's one instance: the host APIs' the run enables.
    #[allow(unused_mut)]
    pub(super) fn plain_extensions(&self) -> Vec<Arc<dyn sdk::InstanceExtension>> {
        let mut extensions = self.extensions();
        #[cfg(feature = "napi-v8")]
        if self.napi.load(Ordering::Relaxed) {
            let context = wasmer_napi::NapiCtx::default();
            extensions.push(Arc::new(wasmer_napi::NapiExtension::new(context)));
        }
        extensions
    }

    /// The instance extensions of the host APIs the run enables and its guests share, which
    /// give them their imports: every instance of a program, or a plain module's one.
    #[allow(unused_mut)]
    fn extensions(&self) -> Vec<Arc<dyn sdk::InstanceExtension>> {
        let mut extensions: Vec<Arc<dyn sdk::InstanceExtension>> = Vec::new();
        #[cfg(feature = "gui")]
        if self.experimental_gui {
            let context = self.gui.get_or_init(Default::default);
            extensions.push(Arc::new(context.extension()));
        }
        #[cfg(feature = "webgpu")]
        if self.experimental_webgpu {
            let context = self.webgpu.get_or_init(|| self.webgpu_builder().build());
            extensions.push(Arc::new(context.extension()));
        }
        #[cfg(feature = "media")]
        if self.experimental_media {
            let handler = media_handler(self.gui_waker());
            extensions.push(Arc::new(wasmer_media::MediaExtension::new(handler)));
        }
        extensions
    }

    /// Wakes the guests that wait for GUI events, if the run has a GUI: they may wait there for
    /// what the GPU or a codec finishes.
    #[cfg(any(feature = "webgpu", feature = "media"))]
    fn gui_waker(&self) -> Option<std::sync::Arc<dyn Fn() + Send + Sync>> {
        #[cfg(feature = "gui")]
        if self.experimental_gui {
            return Some(self.gui.get_or_init(Default::default).event_waker());
        }
        None
    }

    #[cfg(feature = "webgpu")]
    fn webgpu_builder(&self) -> wasmer_webgpu::WebGpuCtxBuilder {
        let builder = wasmer_webgpu::WebGpuCtx::builder();
        match self.gui_waker() {
            Some(wake) => builder.event_waker(wake),
            None => builder,
        }
    }

    /// Runs the command with its windows on the desktop, which WebGPU guests draw on. The window
    /// system's loop belongs to the main thread, so the command moves to another one. The loop
    /// only starts when a guest opens a window.
    #[cfg(feature = "gui-window")]
    pub(super) fn execute_with_gui_windows(self, output: crate::logging::Output) -> ! {
        use std::{sync::Arc, time::Duration};
        use wasmer_gui::native::{CloseBehavior, GuiExit, GuiMainThread, NativeOptions};

        let (main_thread, windows) = GuiMainThread::with_options(NativeOptions {
            // A guest is asked to close, and decides. One that does not even read the request
            // is stuck, and the run ends.
            close: CloseBehavior::RequestThenEnd(Duration::from_secs(2)),
            ..NativeOptions::default()
        });
        // A surface for anything but one of the guest's windows is drawn, and shown to nobody.
        let offscreen = Arc::new(wasmer_webgpu::surface::HeadlessSurfaces::default());
        let surfaces = windows.surfaces(Some(offscreen));
        let gui = wasmer_gui::GuiCtx::builder()
            .window_system(Arc::new(windows))
            .build();
        let _ = self.gui.set(gui.clone());
        let webgpu = self.webgpu_builder().surface_provider(surfaces).build();
        let _ = self.webgpu.set(webgpu.clone());
        match main_thread.run(move || self.execute_inner(output)) {
            Ok(GuiExit::Finished(result)) => super::exit_with_wasi_exit_code(result),
            Ok(GuiExit::Closed) => {
                gui.runtime_control().terminate_all();
                webgpu.runtime_control().terminate_all();
                std::process::exit(0)
            }
            Err(error) => super::exit_with_wasi_exit_code(Err(error)),
        }
    }

    /// Runs the command with windows for the surfaces WebGPU guests present to, on another
    /// thread, as [`Run::execute_with_gui_windows`] does.
    #[cfg(feature = "webgpu-window")]
    pub(super) fn execute_with_webgpu_windows(self, output: crate::logging::Output) -> ! {
        use wasmer_webgpu::window::{WindowExit, WindowHost, WindowOptions};

        let host = WindowHost::with_options(WindowOptions {
            title: self.input.to_string(),
            ..WindowOptions::default()
        });
        let webgpu = self
            .webgpu_builder()
            .surface_provider(host.surfaces())
            .build();
        let _ = self.webgpu.set(webgpu.clone());
        match host.run(move || self.execute_inner(output)) {
            Ok(WindowExit::Finished(result)) => super::exit_with_wasi_exit_code(result),
            // Closing the window is how the user quits a program that draws.
            Ok(WindowExit::Closed) => {
                webgpu.runtime_control().terminate_all();
                std::process::exit(0)
            }
            Err(error) => super::exit_with_wasi_exit_code(Err(error)),
        }
    }
}

/// The media of one command: the system's codecs and audio output.
#[cfg(all(feature = "media", target_os = "macos"))]
fn media_handler(
    wake: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
) -> std::sync::Arc<dyn wasmer_media::runtime::Handler> {
    use wasmer_media::apple::AppleMedia;

    std::sync::Arc::new(match wake {
        Some(wake) => AppleMedia::with_event_waker(wake),
        None => AppleMedia::default(),
    })
}

/// There is no media host for this system yet: every call answers that it is not implemented.
#[cfg(all(feature = "media", not(target_os = "macos")))]
fn media_handler(
    _wake: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
) -> std::sync::Arc<dyn wasmer_media::runtime::Handler> {
    std::sync::Arc::new(wasmer_media::runtime::Disabled)
}
