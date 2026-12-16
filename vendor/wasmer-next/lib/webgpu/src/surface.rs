//! Where guest surfaces present to.
//!
//! `webgpu.h` says nothing about where a presentable surface comes from, and a
//! WASIX guest has no native window handles to offer. So the guest names a
//! target (the `selector` of `WGPUWasixSurfaceSourceCanvas`) and the embedder
//! decides what that name means through a [`SurfaceProvider`].

use std::sync::{Arc, Mutex};

// Preserve the public import path used by WebGPU embedders.
pub use wasmer_gui_surface::{
    Frame, FrameColorSpace, FrameFormat, FrameSink, FrameToneMapping, SurfaceProvider,
    SurfaceTarget, WindowTarget,
};

#[cfg(target_os = "macos")]
pub use wasmer_gui_surface::{
    RetainedContent, RetainedLayer, RetainedMetalBacking, RetainedMetalPresenter,
    RetainedMetalTransaction,
};

/// The default provider: every selector opens a headless target of a fixed
/// size whose frames are dropped. Surfaces work, nothing is shown.
#[derive(Clone, Debug)]
pub struct HeadlessSurfaces {
    width: u32,
    height: u32,
}

impl HeadlessSurfaces {
    pub fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }
}

impl Default for HeadlessSurfaces {
    fn default() -> Self {
        Self::new(640, 480)
    }
}

impl SurfaceProvider for HeadlessSurfaces {
    fn open(&self, _selector: &str) -> Option<SurfaceTarget> {
        Some(SurfaceTarget::Headless(Arc::new(DiscardFrames {
            width: self.width,
            height: self.height,
        })))
    }
}

struct DiscardFrames {
    width: u32,
    height: u32,
}

impl FrameSink for DiscardFrames {
    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn present(&self, _frame: Frame<'_>) {}
}

/// A captured frame, as kept by [`CaptureFrames`].
#[derive(Clone, Debug)]
pub struct CapturedFrame {
    pub index: u64,
    pub width: u32,
    pub height: u32,
    pub format: FrameFormat,
    pub color_space: FrameColorSpace,
    pub tone_mapping: FrameToneMapping,
    pub pixels: Vec<u8>,
}

/// A headless target that keeps the most recent frame's pixels, for tests,
/// screenshots and server-side rendering.
pub struct CaptureFrames {
    width: u32,
    height: u32,
    last: Mutex<Option<CapturedFrame>>,
}

impl CaptureFrames {
    pub fn new(width: u32, height: u32) -> Arc<Self> {
        Arc::new(Self {
            width,
            height,
            last: Mutex::new(None),
        })
    }

    /// The most recently presented frame, if any.
    pub fn last_frame(&self) -> Option<CapturedFrame> {
        self.last
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl FrameSink for CaptureFrames {
    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn wants_pixels(&self) -> bool {
        true
    }

    fn present(&self, frame: Frame<'_>) {
        let captured = CapturedFrame {
            index: frame.index,
            width: frame.width,
            height: frame.height,
            format: frame.format,
            color_space: frame.color_space,
            tone_mapping: frame.tone_mapping,
            pixels: frame.pixels.map(<[u8]>::to_vec).unwrap_or_default(),
        };
        *self
            .last
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(captured);
    }
}

/// Routes every selector to one fixed target.
pub struct SingleSurface(pub SurfaceTarget);

impl SurfaceProvider for SingleSurface {
    fn open(&self, _selector: &str) -> Option<SurfaceTarget> {
        Some(self.0.clone())
    }
}
