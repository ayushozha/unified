//! Host presentation targets shared by Wasmer GUI and renderers.

use std::sync::Arc;

use raw_window_handle::{HasDisplayHandle, HasWindowHandle};

#[cfg(all(target_os = "macos", feature = "iosurface"))]
mod iosurface;
#[cfg(all(target_os = "macos", feature = "iosurface"))]
pub use iosurface::{IoSurface, IoSurfaceInit};
#[cfg(target_os = "macos")]
mod metal_presentation;
pub mod presentation_feedback;
#[cfg(target_os = "macos")]
pub use metal_presentation::{
    RetainedContent, RetainedLayer, RetainedMetalBacking, RetainedMetalPresenter,
    RetainedMetalTransaction,
};

/// Resolves a surface selector to a presentation target.
pub trait SurfaceProvider: Send + Sync + 'static {
    /// Returns the target for `selector`, or `None` to make surface creation
    /// fail. The empty selector asks for the default target.
    fn open(&self, selector: &str) -> Option<SurfaceTarget>;
}

/// Where a renderer presents a frame.
#[derive(Clone)]
pub enum SurfaceTarget {
    /// A native window or view that a renderer can present to directly.
    Window(Arc<dyn WindowTarget>),
    /// An offscreen target that receives each presented frame.
    Headless(Arc<dyn FrameSink>),
}

/// A native window a surface can be created on.
pub trait WindowTarget: HasWindowHandle + HasDisplayHandle + Send + Sync + 'static {
    /// Current size in physical pixels.
    fn size(&self) -> (u32, u32);

    /// Installs a retained Metal presenter on the window's owner thread.
    #[cfg(target_os = "macos")]
    fn retained_metal_presenter(&self) -> Option<Box<dyn RetainedMetalPresenter>> {
        None
    }

    /// Runs `work` on the thread that owns the window, and returns once it
    /// has run. Guests create their surfaces on their own threads, and some
    /// platforms (macOS) only let a presentation surface be attached to a window from
    /// the thread that owns it. The default, for windows without such a rule,
    /// runs `work` right here.
    ///
    /// An implementation that can no longer reach its thread drops `work`
    /// without running it; the guest's surface is then not created.
    fn run_on_owner_thread(&self, work: Box<dyn FnOnce() + Send>) {
        work()
    }

    /// Called on the guest's thread right before each frame is handed to the
    /// window system. Some window systems pace a window's redraws by being
    /// told of its presents (winit's `Window::pre_present_notify`). The
    /// default does nothing.
    fn pre_present(&self) {}

    /// Whether the window wants [`WindowTarget::frame_presented`] called.
    /// Asked on the guest's thread for each frame a renderer takes: one that
    /// can follow its frames to the display only does that work, every frame,
    /// while this says yes. An implementation of `frame_presented` answers
    /// here too. The default says no.
    fn wants_frame_presented(&self) -> bool {
        false
    }

    /// Called once frame `frame` (the surface's presents, counted from 0)
    /// has reached the display, or never will, from a thread of the window
    /// system's. `presented_ago` is how long ago the renderer presented it,
    /// and `displayed_ago` how long ago the display showed it (`None`:
    /// never), both as of the call. Only renderers that can tell call it
    /// ([`presentation_feedback`]), for frames taken while
    /// [`WindowTarget::wants_frame_presented`] said yes. The default does
    /// nothing.
    fn frame_presented(
        &self,
        frame: u64,
        presented_ago: std::time::Duration,
        displayed_ago: Option<std::time::Duration>,
    ) {
        let _ = (frame, presented_ago, displayed_ago);
    }

    /// Called on the guest's thread when the window had no frame to give
    /// because nothing of it can be seen (it is hidden, covered, or behind a
    /// locked screen). Returns when asking again may be worth it, and after
    /// `timeout` at the latest. A window that knows more than the GPU does
    /// can return early, or tell its guest that it cannot be seen. The
    /// default sleeps for `timeout`.
    fn wait_presentable(&self, timeout: std::time::Duration) {
        std::thread::sleep(timeout);
    }
}

/// Pixel layout of a [`Frame`]: four 8-bit channels per pixel, rows top to
/// bottom, no padding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameFormat {
    Rgba8,
    Bgra8,
}

/// The color space of the frame's pixel values. Defaults to sRGB.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FrameColorSpace {
    #[default]
    Srgb,
    DisplayP3,
}

/// How values outside the standard range are meant to be shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FrameToneMapping {
    /// Clamped to the standard dynamic range.
    #[default]
    Standard,
    /// Shown with whatever headroom the display has.
    Extended,
}

/// One frame presented to a headless surface.
pub struct Frame<'a> {
    /// Counts presented frames of this surface, starting at 0.
    pub index: u64,
    pub width: u32,
    pub height: u32,
    pub format: FrameFormat,
    /// How to read the values: nothing is converted on the way here.
    pub color_space: FrameColorSpace,
    pub tone_mapping: FrameToneMapping,
    /// Present only when the sink asked for pixels.
    pub pixels: Option<&'a [u8]>,
}

/// Receives the frames of a headless surface.
pub trait FrameSink: Send + Sync + 'static {
    /// Size the guest is told to configure for, in pixels.
    fn size(&self) -> (u32, u32);

    /// Whether [`FrameSink::present`] wants the pixels. Reading a frame back
    /// from the GPU costs a copy and a wait, so the default is not to.
    fn wants_pixels(&self) -> bool {
        false
    }

    fn present(&self, frame: Frame<'_>);
}
