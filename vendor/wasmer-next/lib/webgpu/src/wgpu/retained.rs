//! Imports an IOSurface into wgpu's Metal backend for retained presentation.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use objc2_io_surface::IOSurfaceRef;
use objc2_metal::{
    MTLDevice, MTLPixelFormat, MTLTextureDescriptor, MTLTextureType, MTLTextureUsage,
};
use wasmer_gui_surface::IoSurfaceInit;
use wgpu::hal::{self, api::Metal};

use super::{DeviceState, Host, Object};
use crate::abi::enums::texture_usage;
use crate::native::retained::{Allocation, Backing, Texture};

pub(crate) type RetainedBacking = Backing<wgpu::Texture>;

const USAGE: u64 = texture_usage::COPY_SRC
    | texture_usage::COPY_DST
    | texture_usage::TEXTURE_BINDING
    | texture_usage::RENDER_ATTACHMENT;

fn import_texture(
    device: &wgpu::Device,
    allocation: &Allocation,
    size: wgpu::Extent3d,
) -> Option<wgpu::Texture> {
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let raw = {
        // SAFETY: the guard borrows the Metal device for texture creation only.
        let metal = unsafe { device.as_hal::<Metal>() }?;
        // SAFETY: dimensions were limited to the device's 2D texture limit.
        let desc = unsafe {
            MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                MTLPixelFormat::RGBA8Unorm,
                size.width as usize,
                size.height as usize,
                false,
            )
        };
        desc.setUsage(MTLTextureUsage::ShaderRead | MTLTextureUsage::RenderTarget);
        // SAFETY: the allocation holds a live IOSurface with this format and
        // size. A nonplanar IOSurface is imported through plane zero.
        let surface = unsafe { allocation.io_surface().cast::<IOSurfaceRef>().as_ref() };
        metal
            .raw_device()
            .newTextureWithDescriptor_iosurface_plane(&desc, surface, 0)?
    };
    // Drop the device guard before entering wgpu again. The native texture
    // was made on this device and its IOSurface was cleared before import.
    // SAFETY: the HAL and wgpu descriptors both describe this exact texture.
    Some(unsafe {
        let texture = hal::metal::Device::texture_from_raw(
            raw,
            format,
            MTLTextureType::Type2D,
            1,
            1,
            size.into(),
        );
        device.create_texture_from_hal::<Metal>(
            texture,
            &wgpu::TextureDescriptor {
                label: Some("wasmer-webgpu retained backing"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: super::convert::texture_usages(USAGE).unwrap(),
                view_formats: &[],
            },
        )
    })
}

fn supported(device: &DeviceState) -> bool {
    device.adapter_info.backend == wgpu::Backend::Metal && !device.link.lost.load(Ordering::Acquire)
}

impl Host {
    pub(crate) fn retained_device_supported(&self, device: u32) -> bool {
        self.device(device).as_deref().is_some_and(supported)
    }

    pub(crate) fn create_retained_backing(&self, device: u32, width: u32, height: u32) -> u32 {
        let Some(state) = self.device(device).filter(|state| supported(state)) else {
            return 0;
        };
        let limit = state.device.limits().max_texture_dimension_2d;
        if width > limit || height > limit {
            return 0;
        }
        let Some(allocation) = self.allocate_retained(width, height, IoSurfaceInit::Zeroed) else {
            return 0;
        };
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let Ok(Some(texture)) = state.catching(|| import_texture(&state.device, &allocation, size))
        else {
            return 0;
        };
        let backing = Arc::new(Backing::new(allocation, texture.clone()));
        let mut wrapped =
            super::TextureState::from_surface(texture, state, USAGE, self.gpu_memory.clone());
        wrapped.retained = Some(backing);
        self.insert(Object::Texture(Arc::new(wrapped)), self.instance_of(device))
    }

    pub(crate) fn retained_texture(&self, handle: u32) -> Option<Texture> {
        let Object::Texture(state) = self.object(handle)? else {
            return None;
        };
        Some(Texture {
            backing: state.retained.clone(),
            device_lost: state.device.link.lost.load(Ordering::Acquire),
        })
    }
}
