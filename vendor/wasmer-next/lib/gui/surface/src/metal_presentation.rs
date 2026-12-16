//! Host bridge to a window system that owns a retained Metal scene.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;

/// A completed graphics buffer with a lifetime the presenter can hold.
///
/// # Safety
/// The IOSurface must remain live for the lifetime of the backing.
pub unsafe trait RetainedMetalBacking: Send + Sync {
    fn io_surface(&self) -> NonNull<c_void>;
    /// Publishes the backing before it becomes visible. The producer must
    /// prevent any further writes while the presenter may still use it.
    fn publish(&self);
}

/// The color or texture to display in a retained layer.
pub enum RetainedContent {
    /// Unpremultiplied sRGB.
    Color([f32; 4]),
    Texture {
        backing: Arc<dyn RetainedMetalBacking>,
        /// Source rectangle in normalized texture coordinates.
        source: [f32; 4],
        /// Use nearest-neighbor sampling instead of linear filtering.
        nearest: bool,
    },
}

pub struct RetainedLayer {
    pub node: u64,
    pub item: u64,
    pub destination: [f32; 4],
    pub clip: [f32; 4],
    pub content: RetainedContent,
}

pub struct RetainedMetalTransaction {
    pub generation: u64,
    pub base_revision: u64,
    pub revision: u64,
    pub size: (u32, u32),
    pub scale: f32,
    pub layers: Vec<RetainedLayer>,
}

/// A window-owned retained presenter.
///
/// # Safety
/// The returned pointer, when present, must be a live CAMetalLayer borrowed
/// for the lifetime of the presenter and usable for renderer surface creation.
pub unsafe trait RetainedMetalPresenter: Send + Sync {
    /// Borrows the CAMetalLayer installed in the window. Called on the window
    /// owner thread while constructing the renderer surface.
    fn metal_layer(&self) -> Option<NonNull<c_void>>;

    /// Validates and atomically installs a replacement or delta.
    fn commit(&self, transaction: RetainedMetalTransaction) -> bool;
    /// Arms the transition to the next ordinary frame if a scene is visible.
    fn watch_fallback(&self);
    /// Discards watchers for a retired swap chain, preserving the visible scene.
    fn invalidate_fallback(&self);
    fn hide(&self);
}
