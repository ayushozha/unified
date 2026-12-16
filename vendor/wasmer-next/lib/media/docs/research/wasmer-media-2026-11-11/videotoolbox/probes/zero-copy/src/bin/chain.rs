//! Steps (a)-(c) and (g): an IOSurface-backed NV12 / P010 CVPixelBuffer
//! (hand-filled, and a real VTDecompressionSession output) -> one MTLTexture
//! per plane on wgpu's own MTLDevice -> wgpu textures -> a BT.709 pass ->
//! readback, compared against CPU-side expectations.

use std::ffi::c_void;

use objc2::rc::Retained;
use zero_copy::*;

const W: u32 = 1920;
const H: u32 = 1080;

fn describe(raw: &RawTexture, label: &str) {
    println!(
        "  {label}: MTLTexture {}x{} pixelFormat={:?} usage={:?} storageMode={:?} iosurfacePlane={} iosurface_id={}",
        raw.width(),
        raw.height(),
        raw.pixelFormat(),
        raw.usage(),
        raw.storageMode(),
        raw.iosurfacePlane(),
        raw.iosurface()
            .map(|surface| unsafe {
                ffi::IOSurfaceGetID(Retained::as_ptr(&surface) as *mut c_void)
            })
            .unwrap_or(0),
    );
}

/// Bytes read back through the wgpu textures versus the CPU-locked planes.
fn plane_bytes_match(gpu: &Gpu, frame: &Frame, planes: &Planes) -> [usize; 2] {
    let mut mismatches = [0usize; 2];
    for plane in 0..2 {
        let (w, h) = frame.plane_size(plane);
        let gpu_bytes = read_texture(
            gpu,
            &planes.textures[plane],
            w,
            h,
            frame.plane_bytes_per_texel(plane) as u32,
        );
        let cpu_bytes = frame.copy_plane(plane);
        assert_eq!(gpu_bytes.len(), cpu_bytes.len());
        mismatches[plane] = gpu_bytes
            .iter()
            .zip(&cpu_bytes)
            .filter(|(a, b)| a != b)
            .count();
    }
    mismatches
}

fn check(name: &str, gpu: &Gpu, frame: &Frame, planes: &Planes, seed: i32, margin: u32) -> bool {
    let renderer = YuvRenderer::new(gpu, frame.w, frame.h, frame.bits);
    let bind_group = renderer.bind(gpu, &planes.views[0], &planes.views[1]);
    renderer.draw(gpu, &bind_group);
    let rendered = renderer.read(gpu);

    let mismatches = plane_bytes_match(gpu, frame, planes);
    println!(
        "  {name}: plane bytes GPU-vs-CPU mismatches: plane0={} plane1={}",
        mismatches[0], mismatches[1]
    );
    // How far the stored samples are from the source pattern (codec loss),
    // over every sample of both planes.
    let mut differing = 0usize;
    let mut worst = 0i32;
    for y in (0..frame.h).step_by(2) {
        for x in (0..frame.w).step_by(2) {
            let stored = frame.read_pixel(x, y);
            let mut want = pattern(frame.bits, seed, x, y);
            if frame.bits == 10 {
                want = want.map(|v| v << 6);
            }
            for channel in 0..3 {
                let delta = (stored[channel] as i32 - want[channel] as i32).abs();
                if delta != 0 {
                    differing += 1;
                    worst = worst.max(delta);
                }
            }
        }
    }
    println!(
        "  {name}: stored samples vs source pattern (every 2nd luma + all chroma): differing={differing} max_abs_diff={worst}{}",
        if frame.bits == 10 { " (in 16-bit units; 64 = one 10-bit code)" } else { "" }
    );
    // Against what the buffer actually holds (read on the CPU).
    let held = compare(&rendered, frame.w, frame.h, margin, 1, |x, y| {
        expected_rgb(frame.bits, frame.read_pixel(x, y))
    });
    // Against the source pattern (differs from `held` by codec loss, if any).
    let source = compare(&rendered, frame.w, frame.h, margin, 1, |x, y| {
        let mut value = pattern(frame.bits, seed, x, y);
        if frame.bits == 10 {
            value = value.map(|v| v << 6);
        }
        expected_rgb(frame.bits, value)
    });
    println!(
        "  {name}: RGB vs CPU-read samples: n={} max_err={:.2} mean_err={:.3} over2={}",
        held.samples, held.max_error, held.mean_error, held.over_2
    );
    println!(
        "  {name}: RGB vs source pattern:   n={} max_err={:.2} mean_err={:.3} over2={}",
        source.samples, source.max_error, source.mean_error, source.over_2
    );
    let center = (BLOCK / 2, BLOCK / 2);
    let got = rendered[(center.1 * frame.w + center.0) as usize];
    println!(
        "  {name}: block(0,0) stored YCbCr={:?} expected RGB={:.1?} rendered RGB={:?}",
        frame.read_pixel(center.0, center.1),
        expected_rgb(frame.bits, frame.read_pixel(center.0, center.1)),
        got
    );
    let ok = mismatches == [0, 0] && held.max_error <= 2.0;
    println!("  {name}: {}", if ok { "PASS" } else { "FAIL" });
    ok
}

fn main() {
    let gpu = Gpu::new(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM).expect("device");
    let info = gpu.adapter.get_info();
    println!(
        "adapter: {} backend={:?} driver={:?}",
        info.name, info.backend, info.driver_info
    );
    println!(
        "MTL_DEBUG_LAYER={:?}",
        std::env::var("MTL_DEBUG_LAYER").ok()
    );
    let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC;
    let mut all_ok = true;

    println!("\n[1] hand-filled '420v' {W}x{H}, IOSurface-backed");
    {
        let frame = Frame::filled(W, H, NV12_VIDEO, 5, true);
        println!(
            "  pixel buffer {}x{} format='{}' iosurface_id={} alloc={} bytes",
            frame.w,
            frame.h,
            fourcc_str(unsafe { ffi::CVPixelBufferGetPixelFormatType(frame.pb) }),
            frame.surface_id(),
            unsafe { ffi::IOSurfaceGetAllocSize(frame.surface()) }
        );
        let planes = wrap_frame(&gpu, &frame, usage);
        describe(&planes.raw[0], "plane 0");
        describe(&planes.raw[1], "plane 1");
        all_ok &= check("filled-nv12", &gpu, &frame, &planes, 5, 2);

        // The same wgpu textures after the CPU rewrites the IOSurface: if the
        // textures alias the surface, the render shows the new content.
        frame.fill(11);
        let renderer = YuvRenderer::new(&gpu, frame.w, frame.h, 8);
        let bind_group = renderer.bind(&gpu, &planes.views[0], &planes.views[1]);
        renderer.draw(&gpu, &bind_group);
        let rendered = renderer.read(&gpu);
        let new = compare(&rendered, W, H, 2, 1, |x, y| {
            expected_rgb(8, pattern(8, 11, x, y))
        });
        let old = compare(&rendered, W, H, 2, 1, |x, y| {
            expected_rgb(8, pattern(8, 5, x, y))
        });
        println!(
            "  aliasing: after CPU refill with seed 11, same textures render seed 11 with max_err={:.2} (vs old seed 5: max_err={:.2})",
            new.max_error, old.max_error
        );
        all_ok &= new.max_error <= 2.0 && old.max_error > 2.0;
    }

    for (label, metal_key) in [
        ("[2] VTDecompressionSession output, H.264 -> '420v', MetalCompatibility key set", true),
        ("[3] same, output attributes as native-media.rs (no Metal key)", false),
    ] {
        println!("\n{label}");
        match Codec::new(W, H, H264, NV12_VIDEO, 4, metal_key) {
            Err(status) => {
                println!("  codec create failed: {status}");
                all_ok = false;
            }
            Ok(codec) => {
                let (hw_enc, hw_dec) = codec.hardware();
                println!(
                    "  hardware encoder={hw_enc} hardware decoder={hw_dec} sample[3]={} bytes",
                    codec.sample_size(3)
                );
                let frame = codec.decode(3).expect("decode");
                println!(
                    "  decoded {}x{} format='{}' iosurface_id={} plane1={:?}",
                    frame.w,
                    frame.h,
                    fourcc_str(unsafe { ffi::CVPixelBufferGetPixelFormatType(frame.pb) }),
                    frame.surface_id(),
                    frame.plane_size(1)
                );
                let planes = wrap_frame(&gpu, &frame, usage);
                describe(&planes.raw[0], "plane 0");
                all_ok &= check("decoded-nv12", &gpu, &frame, &planes, 3, 8);
            }
        }
    }

    println!("\n[4] same decoded frame through CVMetalTextureCacheCreateTextureFromImage");
    {
        let codec = Codec::new(W, H, H264, NV12_VIDEO, 2, true).expect("codec");
        let frame = codec.decode(1).expect("decode");
        let mut status = 0;
        let cache = unsafe {
            ffi::zc_cache_create(Retained::as_ptr(&gpu.raw) as *mut c_void, &mut status)
        };
        println!("  CVMetalTextureCacheCreate -> {status}");
        let mut cv_textures = [std::ptr::null_mut(); 2];
        let mut raws = Vec::new();
        for plane in 0..2 {
            let (mtl_format, _) = plane_formats(8, plane);
            let raw = unsafe {
                ffi::zc_cache_texture(
                    cache,
                    frame.pb,
                    mtl_format.0 as u64,
                    plane as i32,
                    &mut cv_textures[plane],
                    &mut status,
                )
            };
            println!("  CVMetalTextureCacheCreateTextureFromImage(plane {plane}) -> {status}");
            let raw: RawTexture = unsafe { Retained::from_raw(raw.cast()) }.expect("texture");
            describe(&raw, &format!("plane {plane}"));
            raws.push(raw);
        }
        let textures: Vec<wgpu::Texture> = (0..2)
            .map(|plane| {
                let (w, h) = frame.plane_size(plane);
                wrap(&gpu.device, raws[plane].clone(), plane_formats(8, plane).1, w, h, usage)
            })
            .collect();
        let views: Vec<wgpu::TextureView> = textures
            .iter()
            .map(|texture| texture.create_view(&Default::default()))
            .collect();
        let mut textures = textures.into_iter();
        let mut views = views.into_iter();
        let mut raws = raws.into_iter();
        let planes = Planes {
            raw: [raws.next().unwrap(), raws.next().unwrap()],
            textures: [textures.next().unwrap(), textures.next().unwrap()],
            views: [views.next().unwrap(), views.next().unwrap()],
        };
        all_ok &= check("cache-nv12", &gpu, &frame, &planes, 1, 8);
        drop(planes);
        unsafe {
            ffi::CFRelease(cv_textures[0]);
            ffi::CFRelease(cv_textures[1]);
            ffi::zc_cache_flush(cache);
            ffi::CFRelease(cache);
        }
    }

    println!("\n[5] hand-filled 'x420' (P010) {W}x{H} as R16Unorm + RG16Unorm");
    {
        let frame = Frame::filled(W, H, P010_VIDEO, 7, true);
        let planes = wrap_frame(&gpu, &frame, usage);
        describe(&planes.raw[0], "plane 0");
        describe(&planes.raw[1], "plane 1");
        all_ok &= check("filled-p010", &gpu, &frame, &planes, 7, 2);
    }

    println!("\n[6] VTDecompressionSession output, HEVC Main10 -> 'x420'");
    match Codec::new(W, H, HEVC, P010_VIDEO, 4, true) {
        Err(status) => {
            println!("  codec create failed: {status} (item untested)");
            all_ok = false;
        }
        Ok(codec) => {
            let (hw_enc, hw_dec) = codec.hardware();
            println!(
                "  hardware encoder={hw_enc} hardware decoder={hw_dec} sample[2]={} bytes",
                codec.sample_size(2)
            );
            match codec.decode(2) {
                Err(status) => {
                    println!("  decode failed: {status}");
                    all_ok = false;
                }
                Ok(frame) => {
                    println!(
                        "  decoded {}x{} format='{}' iosurface_id={}",
                        frame.w,
                        frame.h,
                        fourcc_str(unsafe { ffi::CVPixelBufferGetPixelFormatType(frame.pb) }),
                        frame.surface_id()
                    );
                    let planes = wrap_frame(&gpu, &frame, usage);
                    describe(&planes.raw[0], "plane 0");
                    all_ok &= check("decoded-p010", &gpu, &frame, &planes, 2, 8);
                }
            }
        }
    }

    gpu.wait();
    println!(
        "\nwgpu uncaptured errors: {}   overall: {}",
        gpu.error_count(),
        if all_ok && gpu.error_count() == 0 { "PASS" } else { "FAIL" }
    );
}
