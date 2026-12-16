//! The macOS retained presentation contract shared by Dawn and wgpu.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use wasmer_gui_surface::{IoSurface, IoSurfaceInit};

use crate::host::{Host, RetainedBacking};
use crate::retained_presentation::{LayerContent, Transaction};
use crate::surface::{
    RetainedContent, RetainedLayer, RetainedMetalBacking, RetainedMetalPresenter,
    RetainedMetalTransaction, WindowTarget,
};

pub(crate) struct Window {
    pub(crate) presenter: Arc<dyn RetainedMetalPresenter>,
    pub(crate) target: Arc<dyn WindowTarget>,
}

pub(crate) struct Texture {
    pub(crate) backing: Option<Arc<RetainedBacking>>,
    pub(crate) device_lost: bool,
}

struct MemoryCharge {
    bytes: u64,
    usage: Arc<super::GpuMemory>,
}

impl Drop for MemoryCharge {
    fn drop(&mut self) {
        self.usage.refund(self.bytes);
    }
}

pub(crate) struct Allocation {
    surface: IoSurface,
    _charge: MemoryCharge,
}

impl Allocation {
    pub(crate) fn io_surface(&self) -> NonNull<c_void> {
        self.surface.as_raw()
    }
}

/// Keeps the native texture and its IOSurface alive while either the guest
/// or the presenter still holds the backing.
pub(crate) struct Backing<T> {
    _texture: T,
    allocation: Allocation,
    published: AtomicBool,
}

impl<T> Backing<T> {
    pub(crate) fn new(allocation: Allocation, texture: T) -> Self {
        Self {
            _texture: texture,
            allocation,
            published: AtomicBool::new(false),
        }
    }

    fn is_writable(&self) -> bool {
        // A Core Animation transaction completion reports animation
        // completion, not when it has stopped reading the IOSurface. Keep a
        // published allocation immutable for the rest of its lifetime.
        !self.published.load(Ordering::Acquire)
    }
}

// SAFETY: Backing owns a live IOSurface reference and keeps the GPU resource
// and its memory charge for the full lifetime of the presenter lease.
unsafe impl<T: Send + Sync> RetainedMetalBacking for Backing<T> {
    fn io_surface(&self) -> NonNull<c_void> {
        self.allocation.io_surface()
    }

    fn publish(&self) {
        self.published.store(true, Ordering::Release);
    }
}

impl Host {
    pub(crate) fn allocate_retained(
        &self,
        width: u32,
        height: u32,
        init: IoSurfaceInit,
    ) -> Option<Allocation> {
        if !(1..=8192).contains(&width) || !(1..=8192).contains(&height) {
            return None;
        }
        let bytes = u64::from(width) * u64::from(height) * 4;
        if !self.gpu_memory.try_charge(bytes) {
            return None;
        }
        let charge = MemoryCharge {
            bytes,
            usage: self.gpu_memory.clone(),
        };
        let surface = IoSurface::new_rgba8(width, height, init)?;
        Some(Allocation {
            surface,
            _charge: charge,
        })
    }

    pub(crate) fn retained_supported(&self, surface: u32, device: u32) -> bool {
        self.instance_of(surface) == self.instance_of(device)
            && self.retained_device_supported(device)
            && self.retained_window(surface).is_some()
    }

    pub(crate) fn retained_can_recycle(&self, handle: u32) -> bool {
        self.retained_texture(handle)
            .is_some_and(|texture| texture.backing.is_none_or(|backing| backing.is_writable()))
    }

    pub(crate) fn retained_hide(&self, surface: u32) {
        if let Some(window) = self.retained_window(surface) {
            window.presenter.hide();
        }
    }

    pub(crate) fn retained_present(&self, surface: u32, update: &Transaction) -> bool {
        let Some(window) = self.retained_window(surface) else {
            return false;
        };
        let instance = self.instance_of(surface);
        let mut layers = Vec::with_capacity(update.layers().len());
        for layer in update.layers() {
            let Some(layer) = layer else {
                return false;
            };
            let content = match layer.content {
                LayerContent::Color(color) => RetainedContent::Color(color),
                LayerContent::Texture {
                    handle,
                    source,
                    nearest,
                } => {
                    if self.instance_of(handle) != instance {
                        return false;
                    }
                    let Some(Texture {
                        backing: Some(backing),
                        device_lost: false,
                    }) = self.retained_texture(handle)
                    else {
                        return false;
                    };
                    RetainedContent::Texture {
                        backing,
                        source,
                        nearest,
                    }
                }
            };
            layers.push(RetainedLayer {
                node: layer.node,
                item: layer.item,
                destination: layer.destination,
                clip: layer.clip,
                content,
            });
        }
        if !window.presenter.commit(RetainedMetalTransaction {
            generation: update.generation,
            base_revision: update.base_revision,
            revision: update.revision,
            size: window.target.size(),
            scale: update.scale,
            layers,
        }) {
            return false;
        }
        window.target.pre_present();
        true
    }
}
