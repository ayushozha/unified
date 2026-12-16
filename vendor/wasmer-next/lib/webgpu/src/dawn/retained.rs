//! Imports an IOSurface into Dawn for retained presentation.

use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::Arc;

use wasmer_gui_surface::IoSurfaceInit;

use super::ffi::{Kind, WGPUDevice, WGPUTexture};
use super::surface::SurfaceState;
use super::texture::TextureState;
use super::{Extra, Host, Native, shared};
use crate::native::retained::{Backing, Texture, Window};

pub(super) const REQUIRED_FEATURES: [u32; 2] = [0x00050024, 0x0005002A];

unsafe extern "C" {
    fn wasmer_dawn_import_retained_texture(
        device: WGPUDevice,
        surface: *mut c_void,
        memory: *mut *mut c_void,
    ) -> WGPUTexture;
    fn wasmer_dawn_release_retained_texture(memory: *mut c_void, texture: WGPUTexture);
}

pub(crate) type RetainedBacking = Backing<DawnTexture>;

pub(crate) struct DawnTexture {
    memory: NonNull<c_void>,
    // Own reference; Native drops its reference before releasing its extra.
    texture: WGPUTexture,
}

// SAFETY: Dawn objects use thread-safe reference counts. The last reference
// to the lease retires this import before releasing the IOSurface.
unsafe impl Send for DawnTexture {}
unsafe impl Sync for DawnTexture {}

impl Drop for DawnTexture {
    fn drop(&mut self) {
        crate::native::autoreleased(|| {
            // SAFETY: the lease owns these two references.
            unsafe { wasmer_dawn_release_retained_texture(self.memory.as_ptr(), self.texture) }
        });
    }
}

impl Host {
    pub(crate) fn retained_device_supported(&self, device: u32) -> bool {
        self.device(device)
            .is_some_and(|device| device.retained_presentation && !device.is_lost())
    }

    pub(crate) fn create_retained_backing(&self, device: u32, width: u32, height: u32) -> u32 {
        let Some(state) = self.device(device) else {
            return 0;
        };
        if !state.retained_presentation {
            return 0;
        }
        let Some(allocation) = self.allocate_retained(width, height, IoSurfaceInit::Producer)
        else {
            return 0;
        };
        let _active = shared(&state.access);
        if state.is_lost() {
            return 0;
        }
        let mut memory = ptr::null_mut();
        // SAFETY: the device and IOSurface stay live through the import.
        let raw = unsafe {
            wasmer_dawn_import_retained_texture(
                state.raw,
                allocation.io_surface().as_ptr(),
                &mut memory,
            )
        };
        let Some(memory) = NonNull::new(memory) else {
            return 0;
        };
        let texture = Arc::new(Backing::new(
            allocation,
            DawnTexture {
                memory,
                texture: raw,
            },
        ));
        // SAFETY: the backing owns the original reference to the live texture.
        unsafe { super::ffi::wgpuTextureAddRef(raw) };
        self.insert(
            Arc::new(Native {
                kind: Kind::Texture,
                raw: raw.cast(),
                device: Some(state.clone()),
                extra: Extra::Texture(TextureState::with_retained_backing(
                    &self.gpu_memory,
                    texture,
                )),
            }),
            self.instance_of(device),
        )
    }

    pub(crate) fn retained_texture(&self, handle: u32) -> Option<Texture> {
        let object = self.object(handle, Kind::Texture)?;
        Some(Texture {
            backing: TextureState::of(&object).and_then(|state| state.retained_backing.clone()),
            device_lost: object.device.as_ref().is_none_or(|device| device.is_lost()),
        })
    }

    pub(crate) fn retained_window(&self, surface: u32) -> Option<Window> {
        let object = self.object(surface, Kind::Surface)?;
        let state = SurfaceState::of(&object)?;
        Some(Window {
            presenter: state.presenter.clone()?,
            target: state.window()?.clone(),
        })
    }
}
