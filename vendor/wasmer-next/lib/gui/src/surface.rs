//! The guest names a window with `wguiWindowGetSurfaceSelector`. A renderer
//! opens that selector through the GUI system's `surfaces` provider.

use std::sync::Arc;

pub use wasmer_gui_surface::*;

use crate::headless::{HeadlessSystem, HeadlessWindow, PresentedFrame};

struct HeadlessSurfaces {
    system: HeadlessSystem,
    fallback: Option<Arc<dyn SurfaceProvider>>,
}

impl SurfaceProvider for HeadlessSurfaces {
    fn open(&self, selector: &str) -> Option<SurfaceTarget> {
        match self.system.window_for_selector(selector) {
            Some(window) => Some(SurfaceTarget::Headless(Arc::new(HeadlessFrames { window }))),
            None => self.fallback.as_ref()?.open(selector),
        }
    }
}

/// A headless window, as something to present frames to.
struct HeadlessFrames {
    window: HeadlessWindow,
}

impl FrameSink for HeadlessFrames {
    fn size(&self) -> (u32, u32) {
        self.window.model().size
    }

    fn wants_pixels(&self) -> bool {
        self.window.captures()
    }

    fn present(&self, frame: Frame<'_>) {
        self.window.present(PresentedFrame {
            width: frame.width,
            height: frame.height,
            bgra: frame.format == FrameFormat::Bgra8,
            pixels: frame.pixels.map(<[u8]>::to_vec).unwrap_or_default(),
        });
    }
}

impl HeadlessSystem {
    /// Opens headless presentation targets by selector. Frames are counted
    /// and kept when the system captures them. Selectors that name no window
    /// here go to `fallback`.
    pub fn surfaces(&self, fallback: Option<Arc<dyn SurfaceProvider>>) -> Arc<dyn SurfaceProvider> {
        Arc::new(HeadlessSurfaces {
            system: self.clone(),
            fallback,
        })
    }
}
