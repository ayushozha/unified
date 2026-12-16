//! Step (f): per-frame cost of importing a decoded frame's IOSurface planes
//! as wgpu textures, against uploading the same two planes with
//! `queue.write_texture`. 600 iterations each, at 1080p and 2160p.
//!
//! "call" is the time inside the calls on the calling thread. After every
//! iteration the device is polled until the GPU is idle (outside the timed
//! region, except in the "+ wait" rows), so the staging memory of 600
//! uploads never piles up. "cpu/frame" is process CPU time (user + system,
//! all threads, getrusage) over the whole loop divided by the iterations, so
//! it also counts work the calls push to other threads of this process.

use std::ffi::c_void;
use std::time::Instant;

use objc2::rc::Retained;
use zero_copy::*;

const ITERATIONS: usize = 600;
const POOL: usize = 8;

struct Row {
    name: &'static str,
    mean: f64,
    median: f64,
    p95: f64,
    max: f64,
    cpu: f64,
}

fn measure(
    gpu: &Gpu,
    name: &'static str,
    wait_inside: bool,
    mut body: impl FnMut(usize),
) -> Row {
    // Warm up: pipelines, pools, page faults.
    for index in 0..16 {
        body(index);
        gpu.wait();
    }
    let mut samples = Vec::with_capacity(ITERATIONS);
    let cpu_before = cpu_micros();
    for index in 0..ITERATIONS {
        let start = Instant::now();
        body(index);
        if wait_inside {
            gpu.wait();
        }
        samples.push(start.elapsed().as_secs_f64() * 1e6);
        if !wait_inside {
            gpu.wait();
        }
    }
    let cpu = (cpu_micros() - cpu_before) as f64 / ITERATIONS as f64;
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    Row {
        name,
        mean: samples.iter().sum::<f64>() / samples.len() as f64,
        median: samples[samples.len() / 2],
        p95: samples[samples.len() * 95 / 100],
        max: *samples.last().unwrap(),
        cpu,
    }
}

fn plane_texture(gpu: &Gpu, format: wgpu::TextureFormat, w: u32, h: u32) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("uploaded plane"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn write_plane(gpu: &Gpu, texture: &wgpu::Texture, bytes: &[u8], row: u32, w: u32, h: u32) {
    gpu.queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(row),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
}

fn run(gpu: &Gpu, w: u32, h: u32) {
    println!("\n=== {w}x{h} NV12, {ITERATIONS} iterations per row, pool of {POOL} IOSurfaces");
    let frames: Vec<Frame> = (0..POOL)
        .map(|seed| Frame::filled(w, h, NV12_VIDEO, seed as i32, true))
        .collect();
    let cpu_planes: Vec<[Vec<u8>; 2]> = frames
        .iter()
        .map(|frame| [frame.copy_plane(0), frame.copy_plane(1)])
        .collect();
    let renderer = YuvRenderer::new(gpu, w, h, 8);
    let usage = wgpu::TextureUsages::TEXTURE_BINDING;
    let mut rows = Vec::new();

    rows.push(measure(gpu, "import: 2 MTLTexture + 2 wgpu texture + 2 views, then drop", false, |i| {
        let planes = wrap_frame(gpu, &frames[i % POOL], usage);
        drop(planes);
    }));

    {
        let surface = frames[0].surface();
        rows.push(measure(gpu, "  of which: 2x newTextureWithDescriptor:iosurface:plane:", false, |_| {
            let y = mtl_plane_texture(&gpu.raw, surface, 0, MTLPixelFormat::R8Unorm, w, h, MTLTextureUsage::ShaderRead, None);
            let c = mtl_plane_texture(&gpu.raw, surface, 1, MTLPixelFormat::RG8Unorm, w / 2, h / 2, MTLTextureUsage::ShaderRead, None);
            drop((y, c));
        }));
        rows.push(measure(gpu, "  IOSurfaceIncrementUseCount + DecrementUseCount pair", false, |_| unsafe {
            ffi::IOSurfaceIncrementUseCount(surface);
            ffi::IOSurfaceDecrementUseCount(surface);
        }));
    }

    {
        let mut status = 0;
        let cache = unsafe {
            ffi::zc_cache_create(Retained::as_ptr(&gpu.raw) as *mut c_void, &mut status)
        };
        assert_eq!(status, 0);
        rows.push(measure(gpu, "import via CVMetalTextureCache (+ wgpu wrap, drop, flush)", false, |i| {
            let frame = &frames[i % POOL];
            let mut cv = [std::ptr::null_mut::<c_void>(); 2];
            let mut status = 0;
            let mut keep = Vec::with_capacity(2);
            for plane in 0..2 {
                let (mtl_format, format) = plane_formats(8, plane);
                let raw = unsafe {
                    ffi::zc_cache_texture(cache, frame.pb, mtl_format.0 as u64, plane as i32, &mut cv[plane], &mut status)
                };
                let raw: RawTexture = unsafe { Retained::from_raw(raw.cast()) }.unwrap();
                let (pw, ph) = frame.plane_size(plane);
                let texture = wrap(&gpu.device, raw, format, pw, ph, usage);
                let view = texture.create_view(&Default::default());
                keep.push((texture, view));
            }
            drop(keep);
            unsafe {
                ffi::CFRelease(cv[0]);
                ffi::CFRelease(cv[1]);
                ffi::zc_cache_flush(cache);
            }
        }));
        unsafe { ffi::CFRelease(cache) };
    }

    rows.push(measure(gpu, "lock + copy both planes out of the IOSurface (CPU)", false, |i| {
        let frame = &frames[i % POOL];
        let planes = [frame.copy_plane(0), frame.copy_plane(1)];
        std::hint::black_box(&planes);
    }));

    let luma = plane_texture(gpu, wgpu::TextureFormat::R8Unorm, w, h);
    let chroma = plane_texture(gpu, wgpu::TextureFormat::Rg8Unorm, w / 2, h / 2);
    let luma_view = luma.create_view(&Default::default());
    let chroma_view = chroma.create_view(&Default::default());
    let upload_bind_group = renderer.bind(gpu, &luma_view, &chroma_view);
    let upload = |i: usize| {
        let planes = &cpu_planes[i % POOL];
        write_plane(gpu, &luma, &planes[0], w, w, h);
        write_plane(gpu, &chroma, &planes[1], w, w / 2, h / 2);
    };

    rows.push(measure(gpu, "upload: 2x queue.write_texture + submit([])", false, |i| {
        upload(i);
        gpu.queue.submit([]);
    }));

    let import_and_draw = |i: usize| {
        let planes = wrap_frame(gpu, &frames[i % POOL], usage);
        let bind_group = renderer.bind(gpu, &planes.views[0], &planes.views[1]);
        renderer.draw(gpu, &bind_group);
    };
    let upload_and_draw = |i: usize| {
        upload(i);
        renderer.draw(gpu, &upload_bind_group);
    };
    rows.push(measure(gpu, "import + bind group + draw + submit", false, import_and_draw));
    rows.push(measure(gpu, "upload + draw + submit", false, upload_and_draw));
    rows.push(measure(gpu, "import + bind group + draw + submit + wait for GPU", true, import_and_draw));
    rows.push(measure(gpu, "upload + draw + submit + wait for GPU", true, upload_and_draw));

    println!(
        "{:<62} {:>9} {:>9} {:>9} {:>9} {:>10}",
        "(microseconds)", "mean", "median", "p95", "max", "cpu/frame"
    );
    for row in rows {
        println!(
            "{:<62} {:>9.1} {:>9.1} {:>9.1} {:>9.1} {:>10.1}",
            row.name, row.mean, row.median, row.p95, row.max, row.cpu
        );
    }
    // Sanity: the last imported frame rendered correctly.
    let rendered = renderer.read(gpu);
    let seed = ((16 + ITERATIONS - 1) % POOL) as i32;
    let diff = compare(&rendered, w, h, 2, 4, |x, y| expected_rgb(8, pattern(8, seed, x, y)));
    println!("check: last frame (seed {seed}) rendered with max_err={:.2}", diff.max_error);
}

fn main() {
    let gpu = Gpu::new(wgpu::Features::empty()).expect("device");
    println!("adapter: {}", gpu.adapter.get_info().name);
    run(&gpu, 1920, 1080);
    run(&gpu, 3840, 2160);
    println!("\nwgpu uncaptured errors: {}", gpu.error_count());
}
