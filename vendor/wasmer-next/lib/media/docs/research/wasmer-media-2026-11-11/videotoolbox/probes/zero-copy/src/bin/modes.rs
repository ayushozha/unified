//! Step (b), the descriptor matrix: which MTLTextureDescriptor usage, storage
//! mode, pixel format and size `newTextureWithDescriptor:iosurface:plane:`
//! accepts for the planes of a '420v' IOSurface, and whether the result
//! samples correctly. One case per process (Metal's validation layer aborts
//! on a bad descriptor), so run it once per case:
//!
//!   modes <storage: default|shared|managed|private> <usage: read|none|target|read+view>
//!         <shape: ok|plane0-as-rg8|plane1-as-r8|plane1-full-size|plane0-half-size|plane0-as-r16>

use zero_copy::*;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (storage, usage, shape) = (args[0].as_str(), args[1].as_str(), args[2].as_str());
    let gpu = Gpu::new(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM).expect("device");
    let frame = Frame::filled(1920, 1080, NV12_VIDEO, 5, true);

    let storage_mode = match storage {
        "default" => None,
        "shared" => Some(MTLStorageMode::Shared),
        "managed" => Some(MTLStorageMode::Managed),
        "private" => Some(MTLStorageMode::Private),
        other => panic!("storage {other}"),
    };
    let mtl_usage = match usage {
        "read" => MTLTextureUsage::ShaderRead,
        "none" => MTLTextureUsage::Unknown,
        "target" => MTLTextureUsage::RenderTarget,
        "read+view" => MTLTextureUsage::ShaderRead | MTLTextureUsage::PixelFormatView,
        other => panic!("usage {other}"),
    };
    // (plane, metal format, wgpu format, width, height) for the two bindings.
    let mut specs = [
        (0usize, MTLPixelFormat::R8Unorm, wgpu::TextureFormat::R8Unorm, 1920u32, 1080u32),
        (1usize, MTLPixelFormat::RG8Unorm, wgpu::TextureFormat::Rg8Unorm, 960u32, 540u32),
    ];
    match shape {
        "ok" => {}
        "plane0-as-rg8" => {
            specs[0].1 = MTLPixelFormat::RG8Unorm;
            specs[0].2 = wgpu::TextureFormat::Rg8Unorm;
        }
        "plane0-as-r16" => {
            specs[0].1 = MTLPixelFormat::R16Unorm;
            specs[0].2 = wgpu::TextureFormat::R16Unorm;
        }
        "plane1-as-r8" => {
            specs[1].1 = MTLPixelFormat::R8Unorm;
            specs[1].2 = wgpu::TextureFormat::R8Unorm;
        }
        "plane1-full-size" => {
            specs[1].3 = 1920;
            specs[1].4 = 1080;
        }
        "plane0-half-size" => {
            specs[0].3 = 960;
            specs[0].4 = 540;
        }
        other => panic!("shape {other}"),
    }

    let mut views = Vec::new();
    let mut keep = Vec::new();
    for (plane, mtl_format, format, w, h) in specs {
        let raw = mtl_plane_texture(
            &gpu.raw,
            frame.surface(),
            plane,
            mtl_format,
            w,
            h,
            mtl_usage,
            storage_mode,
        );
        let Some(raw) = raw else {
            println!("RESULT storage={storage} usage={usage} shape={shape}: plane {plane} -> nil");
            return;
        };
        println!(
            "  plane {plane}: created {}x{} format={:?} usage={:?} storageMode={:?}",
            raw.width(),
            raw.height(),
            raw.pixelFormat(),
            raw.usage(),
            raw.storageMode()
        );
        let texture = wrap(&gpu.device, raw, format, w, h, wgpu::TextureUsages::TEXTURE_BINDING);
        views.push(texture.create_view(&Default::default()));
        keep.push(texture);
    }
    let renderer = YuvRenderer::new(&gpu, 1920, 1080, 8);
    let bind_group = renderer.bind(&gpu, &views[0], &views[1]);
    renderer.draw(&gpu, &bind_group);
    let rendered = renderer.read(&gpu);
    let diff = compare(&rendered, 1920, 1080, 2, 1, |x, y| {
        expected_rgb(8, frame.read_pixel(x, y))
    });
    println!(
        "RESULT storage={storage} usage={usage} shape={shape}: rendered, max_err={:.2} over2={} wgpu_errors={}",
        diff.max_error,
        diff.over_2,
        gpu.error_count()
    );
}
