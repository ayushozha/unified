//! Shared pieces of the zero-copy spike: the C helper's entry points, a
//! headless wgpu 29 Metal device, "IOSurface plane -> MTLTexture -> wgpu
//! texture", and a YCbCr-to-RGB pass with CPU-side expected values.
#![allow(clippy::missing_safety_doc, clippy::too_many_arguments, unused_unsafe)]

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_io_surface::IOSurfaceRef;
pub use objc2_metal::{
    MTLDevice, MTLPixelFormat, MTLResource, MTLStorageMode, MTLTexture, MTLTextureDescriptor,
    MTLTextureType, MTLTextureUsage,
};

pub type RawTexture = Retained<ProtocolObject<dyn MTLTexture>>;
pub type RawDevice = Retained<ProtocolObject<dyn MTLDevice>>;

pub const fn fourcc(code: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*code)
}
pub const NV12_VIDEO: u32 = fourcc(b"420v");
pub const P010_VIDEO: u32 = fourcc(b"x420");
pub const H264: u32 = fourcc(b"avc1");
pub const HEVC: u32 = fourcc(b"hvc1");
pub const BLOCK: u32 = 64;

pub mod ffi {
    use std::ffi::c_void;
    unsafe extern "C" {
        pub fn zc_pattern(bits: i32, seed: i32, x: i32, y: i32, out: *mut u16);
        pub fn zc_fill(pb: *mut c_void, seed: i32) -> i32;
        pub fn zc_make_filled(w: i32, h: i32, fourcc: u32, seed: i32, metal_key: i32)
            -> *mut c_void;
        pub fn zc_read_pixel(pb: *mut c_void, x: i32, y: i32, out: *mut u16) -> i32;
        pub fn zc_copy_plane(pb: *mut c_void, plane: i32, dst: *mut u8, cap: usize) -> isize;
        pub fn zc_codec_create(
            w: i32,
            h: i32,
            codec: u32,
            fourcc: u32,
            nframes: i32,
            metal_key: i32,
            status: *mut i32,
        ) -> *mut c_void;
        pub fn zc_codec_flags(codec: *mut c_void) -> i32;
        pub fn zc_codec_sample_size(codec: *mut c_void, index: i32) -> usize;
        pub fn zc_codec_decode(codec: *mut c_void, index: i32, status: *mut i32) -> *mut c_void;
        pub fn zc_codec_destroy(codec: *mut c_void);
        pub fn zc_cache_create(device: *mut c_void, status: *mut i32) -> *mut c_void;
        pub fn zc_cache_texture(
            cache: *mut c_void,
            pb: *mut c_void,
            mtl_pixel_format: u64,
            plane: i32,
            cv_texture: *mut *mut c_void,
            status: *mut i32,
        ) -> *mut c_void;
        pub fn zc_cache_flush(cache: *mut c_void);
        pub fn zc_on_dealloc(
            object: *mut c_void,
            callback: extern "C" fn(*mut c_void),
            context: *mut c_void,
        );

        pub fn CFRelease(object: *const c_void);
        pub fn CFRetain(object: *const c_void) -> *const c_void;
        pub fn CFGetRetainCount(object: *const c_void) -> isize;
        pub fn CVPixelBufferGetIOSurface(pb: *mut c_void) -> *mut c_void;
        pub fn CVPixelBufferGetWidth(pb: *mut c_void) -> usize;
        pub fn CVPixelBufferGetHeight(pb: *mut c_void) -> usize;
        pub fn CVPixelBufferGetPixelFormatType(pb: *mut c_void) -> u32;
        pub fn CVPixelBufferGetWidthOfPlane(pb: *mut c_void, plane: usize) -> usize;
        pub fn CVPixelBufferGetHeightOfPlane(pb: *mut c_void, plane: usize) -> usize;
        pub fn CVPixelBufferGetBytesPerRowOfPlane(pb: *mut c_void, plane: usize) -> usize;
        pub fn IOSurfaceGetID(surface: *mut c_void) -> u32;
        pub fn IOSurfaceGetUseCount(surface: *mut c_void) -> i32;
        pub fn IOSurfaceIsInUse(surface: *mut c_void) -> u8;
        pub fn IOSurfaceIncrementUseCount(surface: *mut c_void);
        pub fn IOSurfaceDecrementUseCount(surface: *mut c_void);
        pub fn IOSurfaceLookup(id: u32) -> *mut c_void;
        pub fn IOSurfaceGetSeed(surface: *mut c_void) -> u32;
        pub fn IOSurfaceGetAllocSize(surface: *mut c_void) -> usize;
    }
}

pub fn fourcc_str(code: u32) -> String {
    String::from_utf8_lossy(&code.to_be_bytes()).into_owned()
}

/// A retained CVPixelBuffer (released on drop) with a biplanar 4:2:0 layout.
pub struct Frame {
    pub pb: *mut c_void,
    pub w: u32,
    pub h: u32,
    pub bits: u32,
}

impl Frame {
    /// Takes ownership of one retain of `pb`.
    pub unsafe fn from_retained(pb: *mut c_void) -> Frame {
        let format = unsafe { ffi::CVPixelBufferGetPixelFormatType(pb) };
        let bits = if format == NV12_VIDEO { 8 } else { 10 };
        Frame {
            pb,
            w: unsafe { ffi::CVPixelBufferGetWidth(pb) } as u32,
            h: unsafe { ffi::CVPixelBufferGetHeight(pb) } as u32,
            bits,
        }
    }

    pub fn filled(w: u32, h: u32, format: u32, seed: i32, metal_key: bool) -> Frame {
        let pb = unsafe { ffi::zc_make_filled(w as i32, h as i32, format, seed, metal_key as i32) };
        assert!(!pb.is_null(), "CVPixelBufferCreate failed");
        unsafe { Frame::from_retained(pb) }
    }

    pub fn surface(&self) -> *mut c_void {
        let surface = unsafe { ffi::CVPixelBufferGetIOSurface(self.pb) };
        assert!(!surface.is_null(), "pixel buffer is not IOSurface-backed");
        surface
    }

    pub fn surface_id(&self) -> u32 {
        unsafe { ffi::IOSurfaceGetID(self.surface()) }
    }

    /// The stored (Y, Cb, Cr) samples covering luma pixel (x, y).
    pub fn read_pixel(&self, x: u32, y: u32) -> [u16; 3] {
        let mut out = [0u16; 3];
        let status = unsafe { ffi::zc_read_pixel(self.pb, x as i32, y as i32, out.as_mut_ptr()) };
        assert_eq!(status, 0);
        out
    }

    /// One plane, rows tightly packed.
    pub fn copy_plane(&self, plane: usize) -> Vec<u8> {
        let (w, h) = self.plane_size(plane);
        let bytes = (w * h) as usize * self.plane_bytes_per_texel(plane);
        let mut out = vec![0u8; bytes];
        let written =
            unsafe { ffi::zc_copy_plane(self.pb, plane as i32, out.as_mut_ptr(), out.len()) };
        assert_eq!(written, bytes as isize);
        out
    }

    pub fn plane_size(&self, plane: usize) -> (u32, u32) {
        unsafe {
            (
                ffi::CVPixelBufferGetWidthOfPlane(self.pb, plane) as u32,
                ffi::CVPixelBufferGetHeightOfPlane(self.pb, plane) as u32,
            )
        }
    }

    pub fn plane_bytes_per_texel(&self, plane: usize) -> usize {
        (if self.bits == 8 { 1 } else { 2 }) * (if plane == 0 { 1 } else { 2 })
    }

    pub fn fill(&self, seed: i32) {
        assert_eq!(unsafe { ffi::zc_fill(self.pb, seed) }, 0);
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        unsafe { ffi::CFRelease(self.pb) }
    }
}

/// The pattern's (Y, Cb, Cr) at luma pixel (x, y), in code values of `bits`.
pub fn pattern(bits: u32, seed: i32, x: u32, y: u32) -> [u16; 3] {
    let mut out = [0u16; 3];
    unsafe { ffi::zc_pattern(bits as i32, seed, x as i32, y as i32, out.as_mut_ptr()) };
    out
}

/// A VideoToolbox encoder + decoder pair over the pattern.
pub struct Codec {
    raw: *mut c_void,
}

impl Codec {
    pub fn new(
        w: u32,
        h: u32,
        codec: u32,
        format: u32,
        frames: u32,
        metal_key: bool,
    ) -> Result<Codec, i32> {
        let mut status = 0;
        let raw = unsafe {
            ffi::zc_codec_create(
                w as i32,
                h as i32,
                codec,
                format,
                frames as i32,
                metal_key as i32,
                &mut status,
            )
        };
        if raw.is_null() {
            Err(status)
        } else {
            Ok(Codec { raw })
        }
    }

    pub fn hardware(&self) -> (bool, bool) {
        let flags = unsafe { ffi::zc_codec_flags(self.raw) };
        (flags & 1 != 0, flags & 2 != 0)
    }

    pub fn sample_size(&self, index: u32) -> usize {
        unsafe { ffi::zc_codec_sample_size(self.raw, index as i32) }
    }

    pub fn decode(&self, index: u32) -> Result<Frame, i32> {
        let mut status = 0;
        let pb = unsafe { ffi::zc_codec_decode(self.raw, index as i32, &mut status) };
        if pb.is_null() || status != 0 {
            Err(status)
        } else {
            Ok(unsafe { Frame::from_retained(pb) })
        }
    }
}

impl Drop for Codec {
    fn drop(&mut self) {
        unsafe { ffi::zc_codec_destroy(self.raw) }
    }
}

// ---------------------------------------------------------------------------
// wgpu
// ---------------------------------------------------------------------------

pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// The MTLDevice behind `device`, taken out with `as_hal`.
    pub raw: RawDevice,
    /// Errors that reached the uncaptured-error handler.
    pub errors: Arc<AtomicUsize>,
}

impl Gpu {
    pub fn new(features: wgpu::Features) -> Result<Gpu, String> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::METAL;
        descriptor.flags = wgpu::InstanceFlags::debugging();
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
        }))
        .map_err(|error| error.to_string())?;
        let missing = features - adapter.features();
        if !missing.is_empty() {
            return Err(format!("adapter lacks features: {missing:?}"));
        }
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("zero-copy spike"),
            required_features: features,
            required_limits: wgpu::Limits::defaults(),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        }))
        .map_err(|error| error.to_string())?;
        let errors = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&errors);
        device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
            counter.fetch_add(1, Ordering::SeqCst);
            println!("UNCAPTURED wgpu error: {error}");
        }));
        let raw = unsafe {
            device
                .as_hal::<wgpu::hal::api::Metal>()
                .expect("not a Metal device")
                .raw_device()
                .clone()
        };
        Ok(Gpu {
            instance,
            adapter,
            device,
            queue,
            raw,
            errors,
        })
    }

    pub fn wait(&self) {
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll");
    }

    pub fn error_count(&self) -> usize {
        self.errors.load(Ordering::SeqCst)
    }
}

/// Metal and wgpu formats of the two planes of a biplanar 4:2:0 buffer.
pub fn plane_formats(bits: u32, plane: usize) -> (MTLPixelFormat, wgpu::TextureFormat) {
    match (bits, plane) {
        (8, 0) => (MTLPixelFormat::R8Unorm, wgpu::TextureFormat::R8Unorm),
        (8, _) => (MTLPixelFormat::RG8Unorm, wgpu::TextureFormat::Rg8Unorm),
        (_, 0) => (MTLPixelFormat::R16Unorm, wgpu::TextureFormat::R16Unorm),
        (_, _) => (MTLPixelFormat::RG16Unorm, wgpu::TextureFormat::Rg16Unorm),
    }
}

/// `-[MTLDevice newTextureWithDescriptor:iosurface:plane:]`.
pub fn mtl_plane_texture(
    raw: &ProtocolObject<dyn MTLDevice>,
    surface: *mut c_void,
    plane: usize,
    format: MTLPixelFormat,
    width: u32,
    height: u32,
    usage: MTLTextureUsage,
    storage: Option<MTLStorageMode>,
) -> Option<RawTexture> {
    unsafe {
        let descriptor =
            MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                format,
                width as usize,
                height as usize,
                false,
            );
        descriptor.setUsage(usage);
        if let Some(storage) = storage {
            descriptor.setStorageMode(storage);
        }
        let surface: &IOSurfaceRef = &*(surface as *const IOSurfaceRef);
        raw.newTextureWithDescriptor_iosurface_plane(&descriptor, surface, plane)
    }
}

/// `wgpu_hal::metal::Device::texture_from_raw` + `Device::create_texture_from_hal`.
pub fn wrap(
    device: &wgpu::Device,
    raw: RawTexture,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    unsafe {
        let hal = wgpu::hal::metal::Device::texture_from_raw(
            raw,
            format,
            MTLTextureType::Type2D,
            1,
            1,
            wgpu::hal::CopyExtent {
                width,
                height,
                depth: 1,
            },
        );
        device.create_texture_from_hal::<wgpu::hal::api::Metal>(
            hal,
            &wgpu::TextureDescriptor {
                label: Some("media plane"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            },
        )
    }
}

/// Both planes of a frame as wgpu textures over its IOSurface.
pub struct Planes {
    pub raw: [RawTexture; 2],
    pub textures: [wgpu::Texture; 2],
    pub views: [wgpu::TextureView; 2],
}

pub fn wrap_frame(gpu: &Gpu, frame: &Frame, usage: wgpu::TextureUsages) -> Planes {
    let surface = frame.surface();
    let make = |plane: usize| {
        let (mtl_format, format) = plane_formats(frame.bits, plane);
        let (w, h) = frame.plane_size(plane);
        let raw = mtl_plane_texture(
            &gpu.raw,
            surface,
            plane,
            mtl_format,
            w,
            h,
            MTLTextureUsage::ShaderRead,
            None,
        )
        .expect("newTextureWithDescriptor:iosurface:plane: returned nil");
        let texture = wrap(&gpu.device, raw.clone(), format, w, h, usage);
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        (raw, texture, view)
    };
    let (r0, t0, v0) = make(0);
    let (r1, t1, v1) = make(1);
    Planes {
        raw: [r0, r1],
        textures: [t0, t1],
        views: [v0, v1],
    }
}

// ---------------------------------------------------------------------------
// BT.709 limited range YCbCr -> RGB
// ---------------------------------------------------------------------------

const KR: f64 = 0.2126;
const KB: f64 = 0.0722;

/// Expected output for stored samples (8-bit values, or the 16-bit words of
/// the 10-bit formats), in code values of the render target (255 or 1023),
/// before rounding.
pub fn expected_rgb(bits: u32, sample: [u16; 3]) -> [f64; 3] {
    let (y, cb, cr, peak) = if bits == 8 {
        (
            (sample[0] as f64 - 16.0) / 219.0,
            (sample[1] as f64 - 128.0) / 224.0,
            (sample[2] as f64 - 128.0) / 224.0,
            255.0,
        )
    } else {
        (
            (sample[0] as f64 / 64.0 - 64.0) / 876.0,
            (sample[1] as f64 / 64.0 - 512.0) / 896.0,
            (sample[2] as f64 / 64.0 - 512.0) / 896.0,
            1023.0,
        )
    };
    let kg = 1.0 - KR - KB;
    let r = y + 2.0 * (1.0 - KR) * cr;
    let b = y + 2.0 * (1.0 - KB) * cb;
    let g = y - (2.0 * KB * (1.0 - KB) / kg) * cb - (2.0 * KR * (1.0 - KR) / kg) * cr;
    [r, g, b].map(|v| v.clamp(0.0, 1.0) * peak)
}

pub const VERTEX_WGSL: &str = r#"
struct VsOut { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }
@vertex fn vs(@builtin(vertex_index) index: u32) -> VsOut {
    let p = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u)) * 2.0 - 1.0;
    var out: VsOut;
    out.position = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}
"#;

fn fragment_wgsl(bits: u32) -> String {
    // scale: sampled unorm -> code value; then offsets and ranges of BT.709
    // limited range at that depth.
    let (scale, y_off, y_range, c_off, c_range) = if bits == 8 {
        ("255.0", "16.0", "219.0", "128.0", "224.0")
    } else {
        ("(65535.0 / 64.0)", "64.0", "876.0", "512.0", "896.0")
    };
    format!(
        r#"
@group(0) @binding(0) var plane_y: texture_2d<f32>;
@group(0) @binding(1) var plane_c: texture_2d<f32>;
@group(0) @binding(2) var plane_sampler: sampler;
@fragment fn fs(in: VsOut) -> @location(0) vec4<f32> {{
    let y = (textureSample(plane_y, plane_sampler, in.uv).r * {scale} - {y_off}) / {y_range};
    let c = (textureSample(plane_c, plane_sampler, in.uv).rg * {scale} - {c_off}) / {c_range};
    let r = y + 1.5748 * c.y;
    let g = y - 0.18732427 * c.x - 0.46812427 * c.y;
    let b = y + 1.8556 * c.x;
    return vec4<f32>(r, g, b, 1.0);
}}
"#
    )
}

/// Renders two plane textures to an offscreen RGB target and reads it back.
pub struct YuvRenderer {
    pub pipeline: wgpu::RenderPipeline,
    pub layout: wgpu::BindGroupLayout,
    pub sampler: wgpu::Sampler,
    pub target: wgpu::Texture,
    pub target_view: wgpu::TextureView,
    pub width: u32,
    pub height: u32,
    pub bits: u32,
}

pub fn target_format(bits: u32) -> wgpu::TextureFormat {
    if bits == 8 {
        wgpu::TextureFormat::Rgba8Unorm
    } else {
        wgpu::TextureFormat::Rgb10a2Unorm
    }
}

pub fn make_target(gpu: &Gpu, width: u32, height: u32, bits: u32) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rgb target"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: target_format(bits),
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

pub fn fullscreen_pipeline(
    gpu: &Gpu,
    layout: &wgpu::BindGroupLayout,
    fragment: &str,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let module = gpu
        .device
        .create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("yuv"),
            source: wgpu::ShaderSource::Wgsl(format!("{VERTEX_WGSL}\n{fragment}").into()),
        });
    let pipeline_layout = gpu
        .device
        .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(layout)],
            immediate_size: 0,
        });
    gpu.device
        .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("yuv"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            multiview_mask: None,
            cache: None,
        })
}

impl YuvRenderer {
    pub fn new(gpu: &Gpu, width: u32, height: u32, bits: u32) -> YuvRenderer {
        let texture_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = gpu
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("planes"),
                entries: &[
                    texture_entry(0),
                    texture_entry(1),
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });
        let pipeline = fullscreen_pipeline(gpu, &layout, &fragment_wgsl(bits), target_format(bits));
        let sampler = linear_sampler(gpu);
        let target = make_target(gpu, width, height, bits);
        let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
        YuvRenderer {
            pipeline,
            layout,
            sampler,
            target,
            target_view,
            width,
            height,
            bits,
        }
    }

    pub fn bind(
        &self,
        gpu: &Gpu,
        luma: &wgpu::TextureView,
        chroma: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("planes"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(luma),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(chroma),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    pub fn draw(&self, gpu: &Gpu, bind_group: &wgpu::BindGroup) -> wgpu::SubmissionIndex {
        draw_fullscreen(gpu, &self.pipeline, bind_group, &self.target_view)
    }

    /// The target as RGB code values (0..=255 or 0..=1023), row-major.
    pub fn read(&self, gpu: &Gpu) -> Vec<[u16; 3]> {
        read_rgb(gpu, &self.target, self.width, self.height, self.bits)
    }
}

pub fn linear_sampler(gpu: &Gpu) -> wgpu::Sampler {
    gpu.device.create_sampler(&wgpu::SamplerDescriptor {
        label: None,
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    })
}

pub fn draw_fullscreen(
    gpu: &Gpu,
    pipeline: &wgpu::RenderPipeline,
    bind_group: &wgpu::BindGroup,
    target: &wgpu::TextureView,
) -> wgpu::SubmissionIndex {
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
    gpu.queue.submit([encoder.finish()])
}

/// Copies a texture to the CPU: rows tightly packed, `bytes_per_texel` each.
pub fn read_texture(
    gpu: &Gpu,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    bytes_per_texel: u32,
) -> Vec<u8> {
    let row = width * bytes_per_texel;
    let padded = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: padded as u64 * height as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    gpu.queue.submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |result| {
        result.expect("map readback buffer");
    });
    gpu.wait();
    let mapped = buffer.slice(..).get_mapped_range();
    let mut out = Vec::with_capacity((row * height) as usize);
    for y in 0..height as usize {
        let start = y * padded as usize;
        out.extend_from_slice(&mapped[start..start + row as usize]);
    }
    out
}

pub fn read_rgb(
    gpu: &Gpu,
    target: &wgpu::Texture,
    width: u32,
    height: u32,
    bits: u32,
) -> Vec<[u16; 3]> {
    let bytes = read_texture(gpu, target, width, height, 4);
    bytes
        .chunks_exact(4)
        .map(|texel| {
            if bits == 8 {
                [texel[0] as u16, texel[1] as u16, texel[2] as u16]
            } else {
                let word = u32::from_le_bytes([texel[0], texel[1], texel[2], texel[3]]);
                [
                    (word & 0x3ff) as u16,
                    ((word >> 10) & 0x3ff) as u16,
                    ((word >> 20) & 0x3ff) as u16,
                ]
            }
        })
        .collect()
}

/// How far a rendered image is from the expected one.
#[derive(Debug, Default, Clone, Copy)]
pub struct Diff {
    pub samples: usize,
    pub max_error: f64,
    pub mean_error: f64,
    /// Samples off by more than 2 code values.
    pub over_2: usize,
}

/// Compares `rendered` with `expected(x, y)` at every pixel that lies at
/// least `margin` texels inside its 64x64 block (so that neither the linear
/// chroma filter nor codec ringing at block edges enters into it).
pub fn compare(
    rendered: &[[u16; 3]],
    width: u32,
    height: u32,
    margin: u32,
    step: u32,
    expected: impl Fn(u32, u32) -> [f64; 3],
) -> Diff {
    let mut diff = Diff::default();
    let mut total = 0.0;
    let mut y = 0;
    while y < height {
        let mut x = 0;
        while x < width {
            let (ix, iy) = (x % BLOCK, y % BLOCK);
            let inside = ix >= margin
                && ix < BLOCK - margin
                && iy >= margin
                && iy < BLOCK - margin
                && (y / BLOCK + 1) * BLOCK <= height
                && (x / BLOCK + 1) * BLOCK <= width;
            if inside {
                let want = expected(x, y);
                let got = rendered[(y * width + x) as usize];
                for channel in 0..3 {
                    let error = (got[channel] as f64 - want[channel]).abs();
                    diff.max_error = diff.max_error.max(error);
                    total += error;
                    if error > 2.0 {
                        diff.over_2 += 1;
                    }
                }
                diff.samples += 1;
            }
            x += step;
        }
        y += step;
    }
    diff.mean_error = total / (diff.samples.max(1) * 3) as f64;
    diff
}

pub fn retain_count(object: *const c_void) -> isize {
    unsafe { ffi::CFGetRetainCount(object) }
}

/// Process CPU time (user + system, all threads), in microseconds.
pub fn cpu_micros() -> u64 {
    #[repr(C)]
    #[derive(Default)]
    struct Timeval {
        sec: i64,
        usec: i32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct Rusage {
        utime: Timeval,
        stime: Timeval,
        rest: [i64; 14],
    }
    unsafe extern "C" {
        fn getrusage(who: i32, usage: *mut Rusage) -> i32;
    }
    let mut usage = Rusage::default();
    unsafe { getrusage(0, &mut usage) };
    (usage.utime.sec as u64 * 1_000_000 + usage.utime.usec as u64)
        + (usage.stime.sec as u64 * 1_000_000 + usage.stime.usec as u64)
}
