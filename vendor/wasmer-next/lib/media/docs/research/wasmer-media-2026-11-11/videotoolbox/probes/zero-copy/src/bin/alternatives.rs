//! Step (d): the two alternatives to "two plain plane textures".
//!   1. one wgpu texture of TextureFormat::NV12 / P010 with Plane0/Plane1 views;
//!   2. wgpu's ExternalTexture (texture_external in WGSL) over the two planes,
//!      for NV12 and, as an experiment, for P010 planes (R16/RG16).

use std::panic::{catch_unwind, AssertUnwindSafe};

use zero_copy::*;

const W: u32 = 1920;
const H: u32 = 1080;

/// Column-major 4x4 so that rgb = M * (y, cb, cr, 1) for raw sampled unorm
/// values: BT.709, limited range, at the given depth.
fn yuv_matrix(bits: u32) -> [f32; 16] {
    let (scale, y_off, y_range, c_off, c_range) = if bits == 8 {
        (255.0, 16.0, 219.0, 128.0, 224.0)
    } else {
        (65535.0 / 64.0, 64.0, 876.0, 512.0, 896.0)
    };
    let (ay, oy): (f64, f64) = (scale / y_range, -y_off / y_range);
    let (ac, oc): (f64, f64) = (scale / c_range, -c_off / c_range);
    let (r_cr, g_cb, g_cr, b_cb) = (1.5748, -0.18732427, -0.46812427, 1.8556);
    let m = [
        // column 0: y
        [ay, ay, ay, 0.0],
        // column 1: cb
        [0.0, g_cb * ac, b_cb * ac, 0.0],
        // column 2: cr
        [r_cr * ac, g_cr * ac, 0.0, 0.0],
        // column 3: constant
        [oy + r_cr * oc, oy + (g_cb + g_cr) * oc, oy + b_cb * oc, 1.0],
    ];
    let mut out = [0f32; 16];
    for (c, column) in m.iter().enumerate() {
        for (r, value) in column.iter().enumerate() {
            out[c * 4 + r] = *value as f32;
        }
    }
    out
}

fn try_multiplanar(format: wgpu::TextureFormat, feature: wgpu::Features, frame: &Frame) {
    println!("\n-- single {format:?} texture");
    let probe = Gpu::new(wgpu::Features::empty()).expect("device");
    println!(
        "  adapter.features().contains({feature:?}) = {}",
        probe.adapter.features().contains(feature)
    );
    match Gpu::new(feature) {
        Ok(_) => println!("  request_device with the feature: OK"),
        Err(error) => println!("  request_device with the feature: refused: {error}"),
    }
    // Without the feature: what does create_texture / create_texture_from_hal say?
    let descriptor = wgpu::TextureDescriptor {
        label: Some("multiplanar"),
        size: wgpu::Extent3d {
            width: frame.w,
            height: frame.h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    };
    let scope = probe.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let created = catch_unwind(AssertUnwindSafe(|| probe.device.create_texture(&descriptor)));
    let error = pollster::block_on(scope.pop());
    println!(
        "  create_texture: panicked={} error={:?}",
        created.is_err(),
        error.map(|e| e.to_string())
    );

    let (mtl_format, _) = plane_formats(frame.bits, 0);
    let raw = mtl_plane_texture(
        &probe.raw,
        frame.surface(),
        0,
        mtl_format,
        frame.w,
        frame.h,
        MTLTextureUsage::ShaderRead,
        None,
    )
    .unwrap();
    let scope = probe.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let wrapped = catch_unwind(AssertUnwindSafe(|| unsafe {
        let hal = wgpu::hal::metal::Device::texture_from_raw(
            raw,
            format,
            MTLTextureType::Type2D,
            1,
            1,
            wgpu::hal::CopyExtent {
                width: frame.w,
                height: frame.h,
                depth: 1,
            },
        );
        probe
            .device
            .create_texture_from_hal::<wgpu::hal::api::Metal>(hal, &descriptor)
    }));
    let error = pollster::block_on(scope.pop());
    println!(
        "  create_texture_from_hal: panicked={} error={:?}",
        wrapped.is_err(),
        error.map(|e| e.to_string())
    );
}

const EXTERNAL_FS: &str = r#"
@group(0) @binding(0) var frame: texture_external;
@group(0) @binding(1) var frame_sampler: sampler;
@fragment fn fs(in: VsOut) -> @location(0) vec4<f32> {
    return textureSampleBaseClampToEdge(frame, frame_sampler, in.uv);
}
"#;

const EXTERNAL_LOAD_FS: &str = r#"
@group(0) @binding(0) var frame: texture_external;
@group(0) @binding(1) var frame_sampler: sampler;
@fragment fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let size = textureDimensions(frame);
    return textureLoad(frame, vec2<u32>(in.uv * vec2<f32>(size)));
}
"#;

fn try_external(gpu: &Gpu, name: &str, frame: &Frame, fragment: &str, seed: i32) {
    println!("\n-- ExternalTexture over {name} ({})",
        if fragment == EXTERNAL_FS { "textureSampleBaseClampToEdge" } else { "textureLoad + textureDimensions" });
    let errors_before = gpu.error_count();
    let planes = wrap_frame(gpu, frame, wgpu::TextureUsages::TEXTURE_BINDING);
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let external = gpu.device.create_external_texture(
        &wgpu::ExternalTextureDescriptor {
            label: Some("frame"),
            width: frame.w,
            height: frame.h,
            format: wgpu::ExternalTextureFormat::Nv12,
            yuv_conversion_matrix: yuv_matrix(frame.bits),
            gamut_conversion_matrix: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            src_transfer_function: Default::default(),
            dst_transfer_function: Default::default(),
            sample_transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            load_transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        },
        &[&planes.views[0], &planes.views[1]],
    );
    let layout = gpu
        .device
        .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("external"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::ExternalTexture,
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
    let pipeline = fullscreen_pipeline(gpu, &layout, fragment, target_format(frame.bits));
    let sampler = linear_sampler(gpu);
    let bind_group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("external"),
        layout: &layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::ExternalTexture(&external),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
        ],
    });
    let target = make_target(gpu, frame.w, frame.h, frame.bits);
    let view = target.create_view(&Default::default());
    draw_fullscreen(gpu, &pipeline, &bind_group, &view);
    let error = pollster::block_on(scope.pop());
    let rendered = read_rgb(gpu, &target, frame.w, frame.h, frame.bits);
    let held = compare(&rendered, frame.w, frame.h, 8, 1, |x, y| {
        expected_rgb(frame.bits, frame.read_pixel(x, y))
    });
    let source = compare(&rendered, frame.w, frame.h, 8, 1, |x, y| {
        let mut value = pattern(frame.bits, seed, x, y);
        if frame.bits == 10 {
            value = value.map(|v| v << 6);
        }
        expected_rgb(frame.bits, value)
    });
    println!(
        "  validation error: {:?}; uncaptured errors: {}",
        error.map(|e| e.to_string()),
        gpu.error_count() - errors_before
    );
    println!(
        "  RGB vs CPU-read samples: n={} max_err={:.2} mean_err={:.3} over2={}",
        held.samples, held.max_error, held.mean_error, held.over_2
    );
    println!(
        "  RGB vs source pattern:   n={} max_err={:.2} mean_err={:.3} over2={}",
        source.samples, source.max_error, source.mean_error, source.over_2
    );
    println!("  {}", if held.max_error <= 2.0 { "PASS" } else { "FAIL" });
}

fn main() {
    let nv12 = Codec::new(W, H, H264, NV12_VIDEO, 2, true)
        .expect("codec")
        .decode(1)
        .expect("decode");
    let p010 = Frame::filled(W, H, P010_VIDEO, 7, true);

    try_multiplanar(wgpu::TextureFormat::NV12, wgpu::Features::TEXTURE_FORMAT_NV12, &nv12);
    try_multiplanar(wgpu::TextureFormat::P010, wgpu::Features::TEXTURE_FORMAT_P010, &p010);

    println!("\n-- P010 planes (R16Unorm / Rg16Unorm) on a device without TEXTURE_FORMAT_16BIT_NORM");
    {
        let probe = Gpu::new(wgpu::Features::empty()).expect("device");
        println!(
            "  adapter.features().contains(TEXTURE_FORMAT_16BIT_NORM) = {}",
            probe.adapter.features().contains(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM)
        );
        let scope = probe.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let wrapped = catch_unwind(AssertUnwindSafe(|| {
            wrap_frame(&probe, &p010, wgpu::TextureUsages::TEXTURE_BINDING)
        }));
        let error = pollster::block_on(scope.pop());
        println!(
            "  create_texture_from_hal(R16Unorm): panicked={} error={:?}",
            wrapped.is_err(),
            error.map(|e| e.to_string())
        );
    }

    println!("\n-- Features::EXTERNAL_TEXTURE");
    let probe = Gpu::new(wgpu::Features::empty()).expect("device");
    println!(
        "  adapter.features().contains(EXTERNAL_TEXTURE) = {}",
        probe.adapter.features().contains(wgpu::Features::EXTERNAL_TEXTURE)
    );
    // Without the feature on the device:
    {
        let planes = wrap_frame(&probe, &nv12, wgpu::TextureUsages::TEXTURE_BINDING);
        let scope = probe.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let _external = probe.device.create_external_texture(
            &wgpu::ExternalTextureDescriptor {
                label: None,
                width: W,
                height: H,
                format: wgpu::ExternalTextureFormat::Nv12,
                yuv_conversion_matrix: yuv_matrix(8),
                gamut_conversion_matrix: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                src_transfer_function: Default::default(),
                dst_transfer_function: Default::default(),
                sample_transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                load_transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            },
            &[&planes.views[0], &planes.views[1]],
        );
        println!(
            "  create_external_texture on a device without the feature: {:?}",
            pollster::block_on(scope.pop()).map(|e| e.to_string())
        );
    }
    drop(probe);

    match Gpu::new(wgpu::Features::EXTERNAL_TEXTURE | wgpu::Features::TEXTURE_FORMAT_16BIT_NORM) {
        Err(error) => println!("  device with EXTERNAL_TEXTURE refused: {error}"),
        Ok(gpu) => {
            println!("  device with EXTERNAL_TEXTURE: OK");
            try_external(&gpu, "decoded NV12 (R8 + RG8)", &nv12, EXTERNAL_FS, 1);
            try_external(&gpu, "decoded NV12 (R8 + RG8)", &nv12, EXTERNAL_LOAD_FS, 1);
            try_external(&gpu, "P010 planes (R16 + RG16), format Nv12", &p010, EXTERNAL_FS, 7);
            gpu.wait();
            println!("\nuncaptured errors on the EXTERNAL_TEXTURE device: {}", gpu.error_count());
        }
    }
}
