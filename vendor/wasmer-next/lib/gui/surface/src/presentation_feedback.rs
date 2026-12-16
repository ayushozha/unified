//! When frames a renderer presented to a window reach the display.
//!
//! A renderer that presents through a swap chain of its own (Dawn) is not
//! told when a frame is shown, or whether it ever is. Where the platform can
//! tell, a [`PresentationFeedback`] follows each frame there and reports to
//! the window ([`WindowTarget::frame_presented`]), for as long as the window
//! wants to know ([`WindowTarget::wants_frame_presented`]):
//!
//! ```ignore
//! // The renderer took its next frame from the window.
//! let followed = feedback.frame(&*window);
//! // ... the guest draws ...
//! if let Some(frame) = followed {
//!     frame.presenting(&window, index);
//! }
//! // The renderer presents.
//! ```
//!
//! What can tell differs by platform, and so does what a renderer hands over
//! to be followed:
//!
//! - **macOS** (with the `iosurface` feature): the `CAMetalLayer` the
//!   renderer presents to. One from [`PresentationFeedback::new_metal_layer`]
//!   remembers the drawable it last handed out, and Metal says when that
//!   drawable was shown, or that it never was.
//! - **Elsewhere** nothing can yet, so no [`PresentationFeedback`] is ever
//!   made and its frames do not exist: the types are here so that a renderer
//!   is written once. Wayland's `wp_presentation`, X11's Present extension
//!   and DXGI's frame statistics could each be a source.

use std::sync::Arc;

use crate::WindowTarget;

#[cfg(all(target_os = "macos", feature = "iosurface"))]
#[path = "presentation_feedback_metal.rs"]
mod imp;

/// No platform source: neither type has a value.
#[cfg(not(all(target_os = "macos", feature = "iosurface")))]
mod imp {
    use std::sync::Arc;

    use crate::WindowTarget;

    pub(super) enum Source {}
    pub(super) enum Frame {}

    impl Source {
        pub(super) fn frame(&self) -> Option<Frame> {
            match *self {}
        }
    }

    impl Frame {
        pub(super) fn presenting(self, _window: &Arc<dyn WindowTarget>, _index: u64) {
            match self {}
        }
    }
}

/// Follows the frames a renderer presents to one window surface to the
/// display. See the [module](self) for where one can be made.
pub struct PresentationFeedback(imp::Source);

impl PresentationFeedback {
    /// The frame the renderer took from the window just now, to be told of
    /// once it is displayed. `None` when `window` does not want to know
    /// ([`WindowTarget::wants_frame_presented`]), or when which frame it is
    /// cannot be told: that frame is then not reported.
    pub fn frame(&self, window: &dyn WindowTarget) -> Option<Frame> {
        if !window.wants_frame_presented() {
            return None;
        }
        self.0.frame().map(Frame)
    }
}

/// A frame a renderer holds and has not presented yet.
pub struct Frame(imp::Frame);

impl Frame {
    /// Call right before the renderer presents the frame, the surface's
    /// `index`th present. `window` is told once the frame has reached the
    /// display, or never will ([`WindowTarget::frame_presented`]), unless it
    /// has gone by then. A frame that is dropped instead is not reported.
    pub fn presenting(self, window: &Arc<dyn WindowTarget>, index: u64) {
        self.0.presenting(window, index);
    }
}
