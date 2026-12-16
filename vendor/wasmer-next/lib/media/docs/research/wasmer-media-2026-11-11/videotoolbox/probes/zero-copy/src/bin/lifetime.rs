//! Step (e): lifetime.
//!   A. What keeps the IOSurface alive once the CVPixelBuffer is released.
//!   B. Whether VTDecompressionSession's buffer pool recycles a surface that
//!      a live texture still samples, under four holding strategies.
//!   C. When wgpu lets go of an imported MTLTexture relative to GPU
//!      completion, and a host rule built on that.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use objc2::rc::Retained;
use zero_copy::*;

const W: u32 = 1920;
const H: u32 = 1080;

fn surface_state(surface: *mut c_void) -> String {
    unsafe {
        format!(
            "retainCount={} useCount={} isInUse={}",
            ffi::CFGetRetainCount(surface),
            ffi::IOSurfaceGetUseCount(surface),
            ffi::IOSurfaceIsInUse(surface) != 0
        )
    }
}

fn raw_planes(gpu: &Gpu, frame: &Frame) -> [RawTexture; 2] {
    [0, 1].map(|plane| {
        let (format, _) = plane_formats(frame.bits, plane);
        let (w, h) = frame.plane_size(plane);
        mtl_plane_texture(
            &gpu.raw,
            frame.surface(),
            plane,
            format,
            w,
            h,
            MTLTextureUsage::ShaderRead,
            None,
        )
        .unwrap()
    })
}

struct Imported {
    textures: [wgpu::Texture; 2],
    views: [wgpu::TextureView; 2],
}

fn import(gpu: &Gpu, raw: &[RawTexture; 2], bits: u32) -> Imported {
    let textures = [0, 1].map(|plane| {
        wrap(
            &gpu.device,
            raw[plane].clone(),
            plane_formats(bits, plane).1,
            raw[plane].width() as u32,
            raw[plane].height() as u32,
            wgpu::TextureUsages::TEXTURE_BINDING,
        )
    });
    let views = [0, 1].map(|plane| textures[plane].create_view(&Default::default()));
    Imported { textures, views }
}

/// Which pattern seed (0..seeds) the textures currently show, if any.
fn shown_seed(gpu: &Gpu, renderer: &YuvRenderer, imported: &Imported, seeds: i32) -> Option<i32> {
    let bind_group = renderer.bind(gpu, &imported.views[0], &imported.views[1]);
    renderer.draw(gpu, &bind_group);
    let rendered = renderer.read(gpu);
    (0..seeds).find(|&seed| {
        compare(&rendered, W, H, 8, 4, |x, y| {
            expected_rgb(8, pattern(8, seed, x, y))
        })
        .max_error
            <= 2.0
    })
}

fn part_a(gpu: &Gpu) {
    println!("== A. who keeps the IOSurface alive");
    let frame = Frame::filled(W, H, NV12_VIDEO, 5, true);
    let surface = frame.surface();
    let id = frame.surface_id();
    println!("  pixel buffer alive, no texture:         {}", surface_state(surface));
    let raw = raw_planes(gpu, &frame);
    println!("  + 2 MTLTextures over its planes:        {}", surface_state(surface));
    let pb_retain = retain_count(frame.pb);
    drop(frame);
    // Only the textures can be holding the surface now.
    println!(
        "  CVPixelBuffer released (its retainCount was {pb_retain}): {}",
        surface_state(surface)
    );
    let found = unsafe { ffi::IOSurfaceLookup(id) };
    println!("  IOSurfaceLookup({id}) after release: {}", if found.is_null() { "NULL" } else { "found" });
    if !found.is_null() {
        unsafe { ffi::CFRelease(found) };
    }
    let renderer = YuvRenderer::new(gpu, W, H, 8);
    let imported = import(gpu, &raw, 8);
    println!(
        "  textures still render pattern seed: {:?} (expected Some(5))",
        shown_seed(gpu, &renderer, &imported, 12)
    );
    drop(imported);
    gpu.wait();
    let [plane0, plane1] = raw;
    drop(plane0);
    println!("  one MTLTexture released:                {}", surface_state(surface));
    drop(plane1);
    let found = unsafe { ffi::IOSurfaceLookup(id) };
    println!(
        "  both MTLTextures released: IOSurfaceLookup({id}) = {}",
        if found.is_null() { "NULL (surface destroyed)" } else { "found (still alive)" }
    );
    if !found.is_null() {
        unsafe { ffi::CFRelease(found) };
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hold {
    Nothing,
    UseCount,
    PixelBuffer,
    CvMetalTexture,
    /// Textures from the cache, but the CVMetalTexture objects are released
    /// and the cache flushed right away: only the MTLTextures stay.
    CacheMtlTextureOnly,
}

fn part_b(gpu: &Gpu, hold: Hold) {
    const FRAMES: u32 = 24;
    println!("\n== B. decoder pool recycling, host holds: {hold:?}");
    let codec = Codec::new(W, H, H264, NV12_VIDEO, FRAMES, true).expect("codec");
    let renderer = YuvRenderer::new(gpu, W, H, 8);
    let frame0 = codec.decode(0).expect("decode 0");
    let surface = frame0.surface();
    let id = frame0.surface_id();
    println!("  frame 0 decoded into iosurface_id={id}: {}", surface_state(surface));

    let mut cv_textures = [std::ptr::null_mut::<c_void>(); 2];
    let mut cache = std::ptr::null_mut();
    let raw = if matches!(hold, Hold::CvMetalTexture | Hold::CacheMtlTextureOnly) {
        let mut status = 0;
        cache = unsafe { ffi::zc_cache_create(Retained::as_ptr(&gpu.raw) as *mut c_void, &mut status) };
        [0usize, 1].map(|plane| unsafe {
            let texture = ffi::zc_cache_texture(
                cache,
                frame0.pb,
                plane_formats(8, plane).0 .0 as u64,
                plane as i32,
                &mut cv_textures[plane],
                &mut status,
            );
            Retained::from_raw(texture.cast()).expect("cache texture")
        })
    } else {
        raw_planes(gpu, &frame0)
    };
    let imported = import(gpu, &raw, 8);
    println!("  textures created:                        {}", surface_state(surface));
    println!("  texture shows seed {:?}", shown_seed(gpu, &renderer, &imported, FRAMES as i32));
    if hold == Hold::CacheMtlTextureOnly {
        for texture in &mut cv_textures {
            unsafe { ffi::CFRelease(*texture) };
            *texture = std::ptr::null_mut();
        }
        unsafe { ffi::zc_cache_flush(cache) };
        println!("  CVMetalTextures released, cache flushed: {}", surface_state(surface));
    }

    if hold == Hold::UseCount {
        unsafe { ffi::IOSurfaceIncrementUseCount(surface) };
    }
    let kept = if hold == Hold::PixelBuffer {
        Some(frame0)
    } else {
        drop(frame0);
        None
    };
    println!("  after releasing the CVPixelBuffer{}: {}",
        if kept.is_some() { " (NOT released in this case)" } else { "" },
        surface_state(surface));

    let mut ids = Vec::new();
    let mut reused_at = None;
    for index in 1..FRAMES {
        let frame = codec.decode(index).expect("decode");
        let this = frame.surface_id();
        if this == id && reused_at.is_none() {
            reused_at = Some(index);
        }
        ids.push(this);
        // released at once, as a renderer that is done with the frame would
    }
    let mut distinct = ids.clone();
    distinct.sort_unstable();
    distinct.dedup();
    println!(
        "  decoded frames 1..{}: surface ids used = {:?}",
        FRAMES - 1,
        distinct
    );
    println!(
        "  surface {id} handed out again while the texture is alive: {}",
        match reused_at {
            Some(index) => format!("YES, first at frame {index}"),
            None => "no".to_owned(),
        }
    );
    println!(
        "  the texture imported for frame 0 now shows seed {:?}",
        shown_seed(gpu, &renderer, &imported, FRAMES as i32)
    );

    if hold == Hold::UseCount {
        unsafe { ffi::IOSurfaceDecrementUseCount(surface) };
        let mut again = None;
        for index in 1..FRAMES {
            let frame = codec.decode(index).expect("decode");
            if frame.surface_id() == id {
                again = Some(index);
                break;
            }
        }
        println!(
            "  after IOSurfaceDecrementUseCount: surface {id} handed out again: {}",
            match again {
                Some(index) => format!("YES, at frame {index}"),
                None => "no".to_owned(),
            }
        );
    }
    drop(imported);
    drop(raw);
    for texture in cv_textures {
        if !texture.is_null() {
            unsafe { ffi::CFRelease(texture) };
        }
    }
    if !cache.is_null() {
        unsafe {
            ffi::zc_cache_flush(cache);
            ffi::CFRelease(cache);
        }
    }
    gpu.wait();
}

// --- C ---------------------------------------------------------------------

static START: Mutex<Option<Instant>> = Mutex::new(None);
static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn log(event: impl Into<String>) {
    let start = START.lock().unwrap().expect("started");
    let line = format!("{:>9.3} ms  {}", start.elapsed().as_secs_f64() * 1e3, event.into());
    LOG.lock().unwrap().push(line);
}

fn flush_log() {
    for line in LOG.lock().unwrap().drain(..) {
        println!("    {line}");
    }
}

struct HookContext {
    name: &'static str,
    fired: Arc<AtomicBool>,
    /// A surface whose use count this hook gives back, or null.
    surface: *mut c_void,
}

extern "C" fn on_texture_dealloc(context: *mut c_void) {
    let context = unsafe { Box::from_raw(context as *mut HookContext) };
    if !context.surface.is_null() {
        unsafe {
            ffi::IOSurfaceDecrementUseCount(context.surface);
            ffi::CFRelease(context.surface);
        }
    }
    context.fired.store(true, Ordering::SeqCst);
    log(format!("MTLTexture dealloc hook: {}", context.name));
}

fn hook(raw: &RawTexture, name: &'static str, surface: *mut c_void) -> Arc<AtomicBool> {
    let fired = Arc::new(AtomicBool::new(false));
    let context = Box::new(HookContext {
        name,
        fired: Arc::clone(&fired),
        surface,
    });
    unsafe {
        ffi::zc_on_dealloc(
            Retained::as_ptr(raw) as *mut c_void,
            on_texture_dealloc,
            Box::into_raw(context) as *mut c_void,
        )
    };
    fired
}

/// A pass heavy enough that the GPU is still busy when submit returns.
fn heavy_draw(gpu: &Gpu, renderer: &YuvRenderer, bind_group: &wgpu::BindGroup, draws: u32) {
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &renderer.target_view,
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
        pass.set_pipeline(&renderer.pipeline);
        pass.set_bind_group(0, bind_group, &[]);
        for _ in 0..draws {
            pass.draw(0..3, 0..1);
        }
    }
    gpu.queue.submit([encoder.finish()]);
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Release {
    Drop,
    Destroy,
    NeverSubmitted,
    BindGroupKept,
}

fn part_c(gpu: &Gpu, release: Release) {
    println!("\n== C. wgpu release order, case {release:?}");
    *START.lock().unwrap() = Some(Instant::now());
    // A big target so the pass takes a while.
    let renderer = YuvRenderer::new(gpu, 3840, 2160, 8);
    let frame = Frame::filled(W, H, NV12_VIDEO, 5, true);
    let raw = raw_planes(gpu, &frame);
    let fired = hook(&raw[0], "plane 0", std::ptr::null_mut());
    let imported = import(gpu, &raw, 8);
    drop(raw); // wgpu now holds the only references to the MTLTextures
    let bind_group = renderer.bind(gpu, &imported.views[0], &imported.views[1]);
    if release != Release::NeverSubmitted {
        heavy_draw(gpu, &renderer, &bind_group, 400);
        log("queue.submit returned (400 full-screen 4K draws sampling the planes)");
        gpu.queue.on_submitted_work_done(|| log("on_submitted_work_done callback"));
    }
    let Imported { textures, views } = imported;
    let kept_bind_group = match release {
        Release::BindGroupKept => Some(bind_group),
        _ => {
            drop(bind_group);
            None
        }
    };
    drop(views);
    if release == Release::Destroy {
        for texture in &textures {
            texture.destroy();
        }
        log("texture.destroy() called on both planes");
    }
    drop(textures);
    log(format!(
        "guest-side handles dropped (texture, views{}); dealloc hook fired so far: {}",
        if kept_bind_group.is_some() { "; bind group KEPT" } else { ", bind group" },
        fired.load(Ordering::SeqCst)
    ));
    let _ = gpu.device.poll(wgpu::PollType::Poll);
    log(format!(
        "device.poll(Poll) returned; hook fired: {}",
        fired.load(Ordering::SeqCst)
    ));
    gpu.wait();
    log(format!(
        "device.poll(Wait) returned; hook fired: {}",
        fired.load(Ordering::SeqCst)
    ));
    if let Some(bind_group) = kept_bind_group {
        drop(bind_group);
        let _ = gpu.device.poll(wgpu::PollType::Poll);
        log(format!(
            "bind group dropped + poll; hook fired: {}",
            fired.load(Ordering::SeqCst)
        ));
    }
    flush_log();
}

/// The proposed host rule, end to end with the real decoder pool: take a use
/// count at import, give it back from the MTLTexture's dealloc.
fn part_c_rule(gpu: &Gpu) {
    const FRAMES: u32 = 12;
    println!("\n== C. host rule: IOSurfaceIncrementUseCount at import, decrement when the MTLTexture dies");
    *START.lock().unwrap() = Some(Instant::now());
    let codec = Codec::new(W, H, H264, NV12_VIDEO, FRAMES, true).expect("codec");
    let renderer = YuvRenderer::new(gpu, 3840, 2160, 8);
    let frame0 = codec.decode(0).expect("decode");
    let id = frame0.surface_id();
    let surface = frame0.surface();
    let raw = raw_planes(gpu, &frame0);
    // One use count per MTLTexture; each hook also drops a retain it holds
    // on the surface so the pointer stays valid for the decrement.
    let mut fired = Vec::new();
    for (plane, name) in [(0, "plane 0 (use count returned)"), (1, "plane 1 (use count returned)")] {
        unsafe {
            ffi::IOSurfaceIncrementUseCount(surface);
            ffi::CFRetain(surface);
        }
        fired.push(hook(&raw[plane], name, surface));
    }
    let imported = import(gpu, &raw, 8);
    drop(raw);
    drop(frame0); // the media frame is closed by the guest right after import
    log(format!("frame 0 imported from surface {id}, CVPixelBuffer released"));
    let bind_group = renderer.bind(gpu, &imported.views[0], &imported.views[1]);
    heavy_draw(gpu, &renderer, &bind_group, 400);
    log("queue.submit returned");
    gpu.queue.on_submitted_work_done(|| log("on_submitted_work_done callback"));
    drop(bind_group);
    drop(imported);
    log("guest dropped texture, views and bind group");

    let decode_round = |label: &str| {
        let mut reused = None;
        for index in 1..FRAMES {
            let frame = codec.decode(index).expect("decode");
            if frame.surface_id() == id {
                reused = Some(index);
                break;
            }
        }
        log(format!(
            "{label}: decoded frames 1..{}; surface {id} handed out again: {}",
            FRAMES - 1,
            reused.map_or("no".to_owned(), |index| format!("YES at frame {index}"))
        ));
    };
    decode_round("after submit, before the device is polled");
    gpu.wait();
    log(format!(
        "device.poll(Wait) returned; hooks fired: {:?}",
        fired.iter().map(|f| f.load(Ordering::SeqCst)).collect::<Vec<_>>()
    ));
    decode_round("after completion");
    // The pass that ran must have seen frame 0 throughout.
    let rendered = renderer.read(gpu);
    let diff = compare(&rendered, 3840, 2160, 16, 4, |x, y| {
        expected_rgb(8, pattern(8, 0, x / 2, y / 2))
    });
    log(format!(
        "the 4K target shows frame 0 (seed 0): max_err={:.2}",
        diff.max_error
    ));
    flush_log();
}

fn main() {
    let gpu = Gpu::new(wgpu::Features::empty()).expect("device");
    part_a(&gpu);
    for hold in [
        Hold::Nothing,
        Hold::UseCount,
        Hold::PixelBuffer,
        Hold::CvMetalTexture,
        Hold::CacheMtlTextureOnly,
    ] {
        part_b(&gpu, hold);
    }
    for release in [
        Release::Drop,
        Release::Destroy,
        Release::NeverSubmitted,
        Release::BindGroupKept,
    ] {
        part_c(&gpu, release);
    }
    part_c_rule(&gpu);
    gpu.wait();
    println!("\nwgpu uncaptured errors: {}", gpu.error_count());
}
