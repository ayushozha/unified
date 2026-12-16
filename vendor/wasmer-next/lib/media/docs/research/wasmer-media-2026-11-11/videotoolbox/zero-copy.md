# Decoded frame to the GPU without a copy: IOSurface, Metal, wgpu 29

Research date: 2026-11-11. Second pass over section 6 of
`docs/research/wasmer-media-2026-11-11/apple.md`,
which listed the steps of the zero-copy chain and said "the chain as a whole was not run".
This pass ran it.

**Result in one paragraph.** On this machine the whole chain works with the WebGPU
sibling host's exact dependency (wgpu 29.0.4, Metal backend): a `VTDecompressionSession`
output buffer -> `CVPixelBufferGetIOSurface` -> one `MTLTexture` per plane created on
wgpu's own `MTLDevice` -> `texture_from_raw` + `create_texture_from_hal` -> sampled by a
WGSL shader -> RGB that matches the buffer's samples to within 0.5 code values, for 8-bit
NV12 and for 10-bit P010, with zero wgpu validation errors and with Metal's API validation
layer on. The import costs about 5 microseconds per frame at either 1080p or 2160p, against
about 0.44 ms (1080p) and 1.2 ms (2160p) for `queue.write_texture` of the two planes. wgpu's
`ExternalTexture` also works on Metal, including with P010 planes. A single
`TextureFormat::NV12` texture does not exist on Metal in this wgpu. The lifetime hazard is
real and was reproduced: a Metal texture retains the IOSurface but does not mark it "in
use", so the decoder wrote the next frame into a surface a live texture was sampling.

## 0. Tags, environment, how to reproduce

Tags:

- **[V-run]** observed in a probe on this machine. Holds for **macOS 27.0 (26A428), Apple M5 Max** only.
- **[V-hdr]** read in an SDK header or in source, cited as `file:line`.
- **[I]** inferred or from memory; not checked.

Citation prefixes:

| Prefix | Meaning |
|---|---|
| `SDK:` | `/Library/Developer/CommandLineTools/SDKs/MacOSX27.0.sdk/System/Library/Frameworks/` |
| `REG:` | `~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/` (crate sources as published) |
| `WEBGPU:` | `$SCRATCH/refs/webgpu/` (reference checkout of the WebGPU sibling host, read only) |

Versions in the spike's lockfile: wgpu, wgpu-core, wgpu-hal, wgpu-types, naga **29.0.4**;
objc2 0.6.5; objc2-metal 0.3.2; objc2-io-surface 0.3.2. rustc 1.95.0; the Objective-C helper
is built with `/usr/bin/clang`.

Probe sources: `docs/research/wasmer-media-2026-11-11/videotoolbox/probes/zero-copy/`

| File | Purpose |
|---|---|
| `Cargo.toml`, `Cargo.lock`, `build.rs` | one cargo project, five binaries; `build.rs` compiles the helper |
| `src/vt_helper.m` | C entry points: pattern fill, CPU readback, VTCompressionSession + VTDecompressionSession round trip, CVMetalTextureCache, a dealloc hook |
| `src/lib.rs` | headless wgpu device, `as_hal` raw device, IOSurface plane -> MTLTexture -> wgpu texture, BT.709 pass, readback, comparison |
| `src/bin/chain.rs` | steps a, b, c, g |
| `src/bin/modes.rs` | step b: descriptor matrix (usage, storage mode, wrong format, wrong size) |
| `src/bin/alternatives.rs` | step d |
| `src/bin/lifetime.rs` | step e |
| `src/bin/cost.rs` | step f |

Build and run (the working copy with `target/` is
`$SCRATCH/vt/zero-copy/`;
the captured outputs are the `*.out` files there):

```
cd <project directory>
cargo build --release
MTL_DEBUG_LAYER=1 MTL_SHADER_VALIDATION=1 ./target/release/chain
MTL_DEBUG_LAYER=1 ./target/release/alternatives
./target/release/lifetime
./target/release/cost
MTL_DEBUG_LAYER=1 ./target/release/modes <storage> <usage> <shape>     # one case per process
```

Each run takes under 15 seconds, is headless (offscreen targets), and leaves no process.
"wgpu validation on" here means: wgpu-core validation (always on) with an uncaptured-error
handler that counts and prints, plus error scopes around the calls under test, plus Metal's
own API validation (`MTL_DEBUG_LAYER=1`; the log line `Metal API Validation Enabled`
confirms it). The Metal backend of wgpu-hal 29.0.4 does not read `InstanceFlags::VALIDATION`
(no reference in `REG:wgpu-hal-29.0.4/src/metal/`). [V-hdr]

The known content: a grid of flat 64x64 luma blocks, each with its own (Y, Cb, Cr) in video
range, derived from the block position and a seed (`zc_pattern` in `src/vt_helper.m`). For
10-bit the two low bits are used, so a path that drops them fails. Comparison is made at
every pixel at least `margin` texels inside its block (2 for hand-filled buffers, 8 for
decoded ones), so the linear chroma filter at block edges does not enter into it.

## 1. What the headers say

### 1.1 CoreVideo

- `CVPixelBufferGetIOSurface(pixelBuffer)`: "Returns the IOSurface backing the pixel buffer, or NULL if it is not backed by an IOSurface." macOS 10.6, iOS 4.0. [V-hdr] `SDK:CoreVideo.framework/Headers/CVPixelBufferIOSurface.h:46-51`
- `kCVPixelBufferIOSurfacePropertiesKey`: "presence requests buffer allocation via IOSurface"; `kCVPixelBufferMetalCompatibilityKey`: a CFBoolean, no further text. [V-hdr] `SDK:CoreVideo.framework/Headers/CVPixelBuffer.h:245, 247`
- The pool warning: when surfaces are shared between processes "it is important that the CVPixelBufferPool does not reuse CVPixelBuffers whose IOSurfaces are still in use in other processes. CoreVideo and IOSurface will take care of this for if you use IOSurfaceCreateMachPort and IOSurfaceLookupFromMachPort, but NOT if you pass IOSurfaceIDs." [V-hdr] `SDK:.../CVPixelBufferIOSurface.h:56-62`
- `'420v'`: 8-bit 4:2:0 biplanar, luma 16..235, chroma 16..240. `'x420'`: "2 plane YCbCr10 4:2:0, each 10 bits in the MSBs of 16bits, video-range (luma=[64,940] chroma=[64,960])". [V-hdr] `SDK:.../CVPixelBuffer.h:79, 111`
- Lossless and lossy compressed variants exist (`'&8v0'`, `'&xv0'`, `'-8v0'`, ...) with "No CVPlanarPixelBufferInfo struct". [V-hdr] `SDK:.../CVPixelBuffer.h:155-159, 185-187`. A plain R8/RG8 plane mapping cannot describe those; a decoder asked for `'420v'` or `'x420'` does not emit them. [I]
- `CVMetalTextureCacheCreateTextureFromImage(allocator, cache, image, attrs, pixelFormat, width, height, planeIndex, &out)`: macOS 10.11, iOS 8.0. The header's own examples: `MTLPixelFormatR8Unorm` at `width, height`, plane 0 for the luma of a 420v buffer; `MTLPixelFormatRG8Unorm` at `width/2, height/2`, plane 1 for the chroma. [V-hdr] `SDK:CoreVideo.framework/Headers/CVMetalTextureCache.h:96-119`
- The same header: "This creates a live binding between the CVImageBuffer and underlying CVMetalTexture texture object. IMPORTANT NOTE: Clients should retain CVMetalTexture objects until they are done using the images in them. Retaining a CVMetalTexture is your way to indicate that you're still using the image in the buffer, and that it should not be recycled yet." And: CoreVideo "does not explicitly declare any pixel format types to be Metal compatible ... it is the developer's responsibility to choose an appropriate Metal pixel format". [V-hdr] `SDK:.../CVMetalTextureCache.h:84-94`; repeated at `SDK:CoreVideo.framework/Headers/CVMetalTexture.h:40-41`
- Cache housekeeping: textures "age out after one second" by default (`kCVMetalTextureCacheMaximumTextureAgeKey`); `CVMetalTextureCacheFlush` "must be made periodically". [V-hdr] `SDK:.../CVMetalTextureCache.h:31-34, 121-128`
- `kCVMetalTextureUsage` (macOS 10.13) and `kCVMetalTextureStorageMode` (macOS 10.15) set the usage and storage mode of textures the cache creates. [V-hdr] `SDK:.../CVMetalTexture.h:80-89`
- The whole cache API is declared for Objective-C only (`#if defined(__OBJC__) && COREVIDEO_SUPPORTS_METAL`). [V-hdr] `SDK:.../CVMetalTextureCache.h:39-40`. The functions are still plain C symbols; the spike calls them from a `.m` file and hands raw pointers to Rust. [V-run]

### 1.2 IOSurface

- Use count: "CoreVideo and other APIs make use of the IOSurface use count facility to know when it is safe to recycle an IOSurface backed CVPixelBuffer object." "When the global use count of an IOSurface goes to zero, it is no longer considered 'in use' ... anyone attempting to maintain a pool of IOSurfaces to be recycled should not reclaim that IOSurface" while it is non-zero. [V-hdr] `SDK:IOSurface.framework/Headers/IOSurfaceRef.h:394-403`
- There is a per-process count and a system-wide one; the system-wide count goes up by one when a process's count goes 0 -> 1 and back down when it returns to 0 or the process exits. [V-hdr] `SDK:.../IOSurfaceRef.h:405-408`
- `IOSurfaceIncrementUseCount`, `IOSurfaceDecrementUseCount`, `IOSurfaceGetUseCount` ("only provided for logging/debugging purposes and should never be used to determine whether an IOSurface is considered to be 'in use'"), `IOSurfaceIsInUse` ("the only call that should be used for that purpose"). macOS 10.6, iOS 11.0. [V-hdr] `SDK:.../IOSurfaceRef.h:410-428`
- A live Mach port made with `IOSurfaceCreateMachPort` "implicity increase[s] the IOSurface's global use count by one until the port is deleted". [V-hdr] `SDK:.../IOSurfaceRef.h:337-343`
- `IOSurfaceLock` / `IOSurfaceUnlock` only "put a bound on CPU access to the raw IOSurface data", carry a modification seed, and are "not a particularly cheap operation". [V-hdr] `SDK:.../IOSurfaceRef.h:186-208`. Nothing in the header says GPU sampling needs a lock; the spike samples without one. [V-run]
- Plane geometry is queryable from the surface itself: `IOSurfaceGetPlaneCount`, `IOSurfaceGetWidthOfPlane`, `IOSurfaceGetHeightOfPlane`, `IOSurfaceGetBytesPerElementOfPlane`, `IOSurfaceGetPixelFormat`, and since macOS 10.13 per-component bit depth, range and `IOSurfaceGetSubsampling`. [V-hdr] `SDK:.../IOSurfaceRef.h:236-297`

### 1.3 Metal

- `-[MTLDevice newTextureWithDescriptor:iosurface:plane:]`: "Create a new texture from an IOSurface", macOS 10.11, iOS 11.0. The header states no requirement on usage, storage mode, format or size. [V-hdr] `SDK:Metal.framework/Headers/MTLDevice.h:709-717`
- `MTLTexture.iosurface` and `.iosurfacePlane` read the binding back. [V-hdr] `SDK:Metal.framework/Headers/MTLTexture.h:379-389`
- `MTLStorageModeManaged` is deprecated as of macOS 27.0: "Managed storage has no effect on Apple Silicon, use Shared storage instead". [V-hdr] `SDK:Metal.framework/Headers/MTLResource.h:84-86`
- Usage bits: `ShaderRead` 0x1, `ShaderWrite` 0x2, `RenderTarget` 0x4, `PixelFormatView` 0x10. [V-hdr] `SDK:.../MTLTexture.h:99-103`

## 2. What wgpu 29.0.4 says

- `wgpu::Device::as_hal::<A>()` returns the backend device; on Metal, `raw_device()` returns `&Retained<ProtocolObject<dyn MTLDevice>>`. [V-hdr] `REG:wgpu-29.0.4/src/api/device.rs:578-583`; `REG:wgpu-hal-29.0.4/src/metal/device.rs:396-398`
- `wgpu_hal::metal::Device::texture_from_raw(raw, format, raw_type, array_layers, mip_levels, copy_size)` builds a hal texture around an existing `MTLTexture`. It takes no drop callback in 29.0.4. [V-hdr] `REG:wgpu-hal-29.0.4/src/metal/device.rs:358-374`
- **wgpu-hal 30.0.1 adds one**: `texture_from_raw(..., drop_callback: Option<DropCallback>)`, with `DropCallback = Box<dyn FnOnce() + Send + Sync>`, "A callback to signal that wgpu is no longer using a resource". [V-hdr] `REG:wgpu-hal-30.0.1/src/metal/device.rs:415-433`; `REG:wgpu-hal-30.0.1/src/lib.rs:342-344`. Not run in this pass.
- `unsafe Device::create_texture_from_hal::<A>(hal_texture, &TextureDescriptor)`; safety contract: created from this device's internal handle, respecting `desc`, initialized. [V-hdr] `REG:wgpu-29.0.4/src/api/device.rs:316-344`
- What wgpu-core does with it: it checks the format against the device's features (`describe_format_features`), counts the texture, and creates the `Texture` with `TextureClearMode::None`. It does not check size, mip count or usage against the Metal texture. [V-hdr] `REG:wgpu-core-29.0.4/src/device/resource.rs:1227-1256`
- A default view of such a texture is the same `MTLTexture`, not a new object: when format, type and range all match, hal returns `texture.raw.to_owned()`. [V-hdr] `REG:wgpu-hal-29.0.4/src/metal/device.rs:549-570`
- **Multi-planar formats are not available on Metal.** `TextureFormat::NV12` and `P010` need `Features::TEXTURE_FORMAT_NV12` / `TEXTURE_FORMAT_P010` [V-hdr] `REG:wgpu-types-29.0.4/src/texture/format.rs:864-865`; only the DX12 and Vulkan adapters ever set those [V-hdr] `REG:wgpu-hal-29.0.4/src/dx12/adapter.rs:480, 562`, `REG:wgpu-hal-29.0.4/src/vulkan/adapter.rs:985, 1003`; the Metal adapter reports no capabilities for them and its format mapping is `unreachable!()` [V-hdr] `REG:wgpu-hal-29.0.4/src/metal/adapter.rs:317-318, 1443-1444`. Unchanged in 30.0.1 [V-hdr] `REG:wgpu-hal-30.0.1/src/metal/adapter.rs:332-333, 1673-1674`.
- `R16Unorm` / `Rg16Unorm` need `Features::TEXTURE_FORMAT_16BIT_NORM` ("native only"; Vulkan, DX12, Metal). The Metal adapter always advertises it. [V-hdr] `REG:wgpu-types-29.0.4/src/features.rs:640-649`; `REG:wgpu-hal-29.0.4/src/metal/adapter.rs:1045`
- `Features::EXTERNAL_TEXTURE`: "Supported platforms: DX12, Metal"; the doc says it "should really be a DownlevelFlags" and "the implementation is currently in-progress". It is not in the experimental mask (its name has no `EXPERIMENTAL_` prefix), so no `ExperimentalFeatures` opt-in is needed. The Metal adapter always advertises it. [V-hdr] `REG:wgpu-types-29.0.4/src/features.rs:1023-1038, 1810-1812, 2024-2028`; `REG:wgpu-hal-29.0.4/src/metal/adapter.rs:1050`
- `Device::create_external_texture(&ExternalTextureDescriptor, planes: &[&TextureView])`. [V-hdr] `REG:wgpu-29.0.4/src/api/device.rs:346-358`
- `ExternalTextureFormat` is `Rgba`, `Nv12` ("R8Unorm Y plane, and Rg8Unorm interleaved CbCr plane") or `Yu12`. [V-hdr] `REG:wgpu-types-29.0.4/src/texture/external_texture.rs:12-20`
- What wgpu-core actually validates per plane: single-sampled, 2D, sample type `Float { filterable: true }`, `TEXTURE_BINDING` usage, and the **component count** (1 then 2 for `Nv12`). It does not compare the plane format with R8/RG8. [V-hdr] `REG:wgpu-core-29.0.4/src/device/resource.rs:2073-2122`. So R16/RG16 planes pass; confirmed by running (3.4).
- The conversion in the generated Metal shader is `srcGammaRgb = (params.yuv_conversion_matrix * float4(y, uv, 1.0)).rgb`: a column-major 4x4 applied to the raw sampled values, so range expansion, bit-depth scale and matrix all go into that one matrix. [V-hdr] `REG:naga-29.0.4/src/back/msl/writer.rs:6158`
- An external texture binding is lowered to three `texture2d` plus a parameter buffer; wgpu-core creates that buffer (`UNIFORM | COPY_DST`) and writes it at creation. [V-hdr] `REG:naga-29.0.4/src/back/msl/mod.rs:46-68`; `REG:wgpu-core-29.0.4/src/device/resource.rs:2124-2137`
- Keeping a sampled texture alive is done twice over:
  - wgpu-hal's Metal command buffers retain their resources by default (`retain_command_buffer_references: true`, so `queue.commandBuffer()` and not `commandBufferWithUnretainedReferences`). [V-hdr] `REG:wgpu-hal-29.0.4/src/metal/mod.rs:379-389`; `REG:wgpu-hal-29.0.4/src/metal/command.rs:457, 478-483`
  - wgpu-core drops a submission's resource references only when it triages completed submissions, in the same pass that collects the work-done closures. [V-hdr] `REG:wgpu-core-29.0.4/src/device/life.rs:298-325`
  - `Texture::destroy` does not free at once either: the raw texture is scheduled for destruction after the texture's latest submission. [V-hdr] `REG:wgpu-core-29.0.4/src/resource.rs:1445-1492`
- `Queue::on_submitted_work_done(callback)`: runs when "the previous `Queue::submit` finishes executing on the GPU", on the thread that next calls `submit`, `poll` or `poll_all`. [V-hdr] `REG:wgpu-29.0.4/src/api/queue.rs:288-305`
- **A build detail**: wgpu-hal 29.0.4 enables objc2-metal 0.3.2 without its `objc2-io-surface` feature [V-hdr] `REG:wgpu-hal-29.0.4/Cargo.toml:409-449`, and `newTextureWithDescriptor_iosurface_plane` and `MTLTexture::iosurface` are behind that feature [V-hdr] `REG:objc2-metal-0.3.2/src/generated/MTLDevice.rs:980-1002`, `REG:objc2-metal-0.3.2/src/generated/MTLTexture.rs:673-677`. The embedding crate must depend on `objc2-metal = { version = "0.3.2", features = ["objc2-io-surface"] }` itself; cargo then unifies the feature into the one objc2-metal that wgpu-hal uses, and the types line up. [V-run] (the spike's `Cargo.toml`; it compiles and runs)

## 3. The spike

### 3.1 Steps a, b, c: NV12, hand-filled and decoded (`chain`)

Path under test, in `src/lib.rs`:

1. `CVPixelBufferGetIOSurface(pb)`.
2. `MTLTextureDescriptor texture2DDescriptorWithPixelFormat:width:height:mipmapped:NO`, usage `ShaderRead`, then `newTextureWithDescriptor:iosurface:plane:` on `device.as_hal::<Metal>().raw_device()`: plane 0 `R8Unorm` at the plane's size, plane 1 `RG8Unorm` at the plane's size.
3. `wgpu::hal::metal::Device::texture_from_raw(raw, format, MTLTextureType::Type2D, 1, 1, CopyExtent)` then `device.create_texture_from_hal::<Metal>(hal, &TextureDescriptor { usage: TEXTURE_BINDING | COPY_SRC, .. })`, then `create_view(default)`.
4. A render pipeline with two `texture_2d<f32>` bindings and a linear sampler, a BT.709 limited-range fragment shader, an `Rgba8Unorm` offscreen target of the frame's size, `copy_texture_to_buffer`, map, compare.

Two independent checks per case: (i) the planes read back **through the wgpu textures** (`copy_texture_to_buffer`) byte for byte against the planes read with `CVPixelBufferLockBaseAddress`; (ii) the rendered RGB against RGB computed in f64 from the CPU-read samples.

Output, verbatim (`MTL_DEBUG_LAYER=1 MTL_SHADER_VALIDATION=1 ./target/release/chain`):

```
2026-11-11 12:37:42.315 chain[82963:623079] Metal API Validation Enabled
2026-11-11 12:37:42.316 chain[82963:623079] Metal GPU Validation Enabled
adapter: Apple M5 Max backend=Metal driver=""

[1] hand-filled '420v' 1920x1080, IOSurface-backed
  pixel buffer 1920x1080 format='420v' iosurface_id=183 alloc=3114784 bytes
  plane 0: MTLTexture 1920x1080 pixelFormat=MTLPixelFormat(10) usage=MTLTextureUsage(1) storageMode=MTLStorageMode(1) iosurfacePlane=0 iosurface_id=183
  plane 1: MTLTexture 960x540 pixelFormat=MTLPixelFormat(30) usage=MTLTextureUsage(1) storageMode=MTLStorageMode(1) iosurfacePlane=1 iosurface_id=183
  filled-nv12: plane bytes GPU-vs-CPU mismatches: plane0=0 plane1=0
  filled-nv12: RGB vs CPU-read samples: n=1728000 max_err=0.50 mean_err=0.164 over2=0
  filled-nv12: block(0,0) stored YCbCr=[61, 78, 164] expected RGB=[116.9, 43.9, 0.0] rendered RGB=[117, 44, 0]
  filled-nv12: PASS
  aliasing: after CPU refill with seed 11, same textures render seed 11 with max_err=0.50 (vs old seed 5: max_err=255.00)

[2] VTDecompressionSession output, H.264 -> '420v', MetalCompatibility key set
  hardware encoder=true hardware decoder=true sample[3]=6376 bytes
  decoded 1920x1080 format='420v' iosurface_id=188 plane1=(960, 540)
  decoded-nv12: plane bytes GPU-vs-CPU mismatches: plane0=0 plane1=0
  decoded-nv12: stored samples vs source pattern (every 2nd luma + all chroma): differing=0 max_abs_diff=0
  decoded-nv12: RGB vs CPU-read samples: n=1105920 max_err=0.50 mean_err=0.171 over2=0
  decoded-nv12: RGB vs source pattern:   n=1105920 max_err=0.50 mean_err=0.171 over2=0
  decoded-nv12: PASS

[3] same, output attributes as native-media.rs (no Metal key)
  ... decoded-nv12: plane bytes GPU-vs-CPU mismatches: plane0=0 plane1=0
  ... decoded-nv12: RGB vs CPU-read samples: n=1105920 max_err=0.50 mean_err=0.171 over2=0
  decoded-nv12: PASS

[4] same decoded frame through CVMetalTextureCacheCreateTextureFromImage
  CVMetalTextureCacheCreate -> 0
  CVMetalTextureCacheCreateTextureFromImage(plane 0) -> 0
  plane 0: MTLTexture 1920x1080 pixelFormat=MTLPixelFormat(10) usage=MTLTextureUsage(23) storageMode=MTLStorageMode(1) iosurfacePlane=0 iosurface_id=188
  cache-nv12: plane bytes GPU-vs-CPU mismatches: plane0=0 plane1=0
  cache-nv12: stored samples vs source pattern (every 2nd luma + all chroma): differing=4 max_abs_diff=1
  cache-nv12: RGB vs CPU-read samples: n=1105920 max_err=0.50 mean_err=0.166 over2=0
  cache-nv12: PASS

wgpu uncaptured errors: 0   overall: PASS
```

(Some lines of each case are omitted here, and case 3's are shortened with `...`; the full output is `chain.out` in the working copy.)

Findings:

- **The chain works end to end.** A `VTDecompressionSession` output (hardware H.264 decode, `'420v'`) sampled through wgpu textures over its IOSurface planes renders the right RGB: maximum error 0.50 code values over 1,105,920 compared pixels, which is rounding. [V-run]
- **It is the same memory.** Reading the planes back through the wgpu textures gives exactly the CPU-locked bytes (0 mismatches in 2,073,600 + 1,036,800 bytes), and rewriting the buffer on the CPU changes what the already-created textures render, with no new texture and no upload call. [V-run]
- **wgpu accepts it without complaint.** No validation error from `create_texture_from_hal`, view creation, bind group creation, the draw, or `copy_texture_to_buffer`; Metal's validation layer also stays silent. [V-run]
- **Required usage**: `MTLTextureUsageShaderRead` on the Metal descriptor, `TEXTURE_BINDING` on the wgpu descriptor. `COPY_SRC` on the wgpu side also works with a `ShaderRead`-only Metal texture (the plane readback is a blit). [V-run]
- **`kCVPixelBufferMetalCompatibilityKey` is not required** for this on macOS 27: the decoder attributes of `native-media.rs` (pixel format + empty IOSurface properties) give buffers that import and sample the same. [UNSUPPORTED, see Verification] [V-run]. Whether that holds on older systems or on iOS was not tested; setting the key costs nothing. [I]
- **The CVMetalTextureCache route works equally** and yields textures with usage 0x17 (read, write, render target, pixel-format view) instead of 0x01. [V-run]
- The H.264 round trip of this flat-block pattern is exact or nearly so (0 to 4 samples differ by 1). That is a property of the pattern, not a claim about the codec. The buffers are still genuine decoder output: `hardware decoder=true`, their surfaces come from the decoder's pool, and the HEVC case below does differ from its source. [V-run]

### 3.2 Step b: descriptor matrix (`modes`)

One case per process, each run with and without the Metal validation layer. `MTLStorageMode`: 0 Shared, 1 Managed, 2 Private. [V-hdr] `SDK:Metal.framework/Headers/MTLResource.h:84-86`

| Descriptor | Validation layer on | Validation layer off |
|---|---|---|
| storage default, usage ShaderRead | texture reports `storageMode=1` (Managed); renders, max_err 0.50 | same |
| storage Shared | reports `storageMode=0`; renders, max_err 0.50 | same |
| storage Managed | renders, max_err 0.50 | same |
| storage **Private** | **abort**: `IOSurface textures must use MTLStorageModeManaged or MTLStorageModeShared` | no error; texture reports `storageMode=2`; renders correctly |
| usage Unknown (0) | Metal substitutes usage 0x17; renders | same |
| usage **RenderTarget only** | **abort** at draw: `Shader reads texture (plane_y[0]) whose usage (0x04) doesn't specify MTLTextureUsageShaderRead (0x01)` | renders correctly |
| usage ShaderRead + PixelFormatView | renders | same |
| plane 0 declared `RG8Unorm` (should be R8) | **no error**; renders garbage, max_err 217.93 | same |
| plane 0 declared `R16Unorm` | **no error**; garbage | same |
| plane 1 declared `R8Unorm` | **no error**; garbage, max_err 255 | same |
| plane 1 declared 1920x1080 (plane is 960x540) | **no error**; garbage, max_err 255 | same |
| plane 0 declared 960x540 (plane is 1920x1080) | **no error**; garbage | same |

Verbatim, the two aborts and one mismatch:

```
-[MTLDebugDevice newTextureWithDescriptor:iosurface:plane:]:2917: failed assertion `Texture Descriptor Validation
IOSurface textures must use MTLStorageModeManaged or MTLStorageModeShared
-[MTLDebugRenderCommandEncoder validateCommonDrawErrors:]:6032: failed assertion `Draw Errors Validation
Fragment Function(fs): Shader reads texture (plane_y[0]) whose usage (0x04) doesn't specify MTLTextureUsageShaderRead (0x01)
RESULT storage=default usage=read shape=plane1-full-size: rendered, max_err=255.00 over2=4350197 wgpu_errors=0
```

Findings:

- Use storage mode **Shared** (or leave the default) and usage **ShaderRead**. Private is rejected by Metal's own validation, and Managed is deprecated as of this SDK. [V-run] + [V-hdr] `SDK:.../MTLResource.h:85`
- **Metal does not check the descriptor's format or size against the IOSurface plane**, even with its validation layer on, and neither does wgpu. A texture twice the size of the plane was created and sampled without any error. What it read beyond the plane was not determined. [V-run]. So the importing host must take the plane count, each plane's size and the element size from the surface (`IOSurfaceGetWidthOfPlane` and friends, 1.2) and from the buffer's pixel format, and must never accept them from a guest. [I] for the consequence; the missing check is [V-run]

### 3.3 Step g: 10-bit P010 (`chain`, cases 5 and 6)

Same path with `R16Unorm` / `RG16Unorm`, a device with `Features::TEXTURE_FORMAT_16BIT_NORM`, a shader that scales the sample by 65535/64 before the 10-bit BT.709 offsets, and an `Rgb10a2Unorm` target so the comparison is in 10-bit code values.

```
[5] hand-filled 'x420' (P010) 1920x1080 as R16Unorm + RG16Unorm
  plane 0: MTLTexture 1920x1080 pixelFormat=MTLPixelFormat(20) usage=MTLTextureUsage(1) storageMode=MTLStorageMode(1) iosurfacePlane=0 iosurface_id=183
  plane 1: MTLTexture 960x540 pixelFormat=MTLPixelFormat(60) usage=MTLTextureUsage(1) storageMode=MTLStorageMode(1) iosurfacePlane=1 iosurface_id=183
  filled-p010: plane bytes GPU-vs-CPU mismatches: plane0=0 plane1=0
  filled-p010: RGB vs CPU-read samples: n=1728000 max_err=0.50 mean_err=0.169 over2=0
  filled-p010: block(0,0) stored YCbCr=[42944, 14272, 56832] expected RGB=[1023.0, 569.7, 96.6] rendered RGB=[1023, 570, 97]
  filled-p010: PASS

[6] VTDecompressionSession output, HEVC Main10 -> 'x420'
  hardware encoder=true hardware decoder=true sample[2]=6268 bytes
  decoded 1920x1080 format='x420' iosurface_id=202
  decoded-p010: plane bytes GPU-vs-CPU mismatches: plane0=0 plane1=0
  decoded-p010: stored samples vs source pattern (every 2nd luma + all chroma): differing=2031 max_abs_diff=832 (in 16-bit units; 64 = one 10-bit code)
  decoded-p010: RGB vs CPU-read samples: n=1105920 max_err=0.50 mean_err=0.168 over2=0
  decoded-p010: PASS
```

And on a device created without the feature (`alternatives`):

```
-- P010 planes (R16Unorm / Rg16Unorm) on a device without TEXTURE_FORMAT_16BIT_NORM
  adapter.features().contains(TEXTURE_FORMAT_16BIT_NORM) = true
  create_texture_from_hal(R16Unorm): panicked=false error=Some("Validation Error ... Texture format R16Unorm can't be used due to missing features ... TEXTURE_FORMAT_16BIT_NORM ... are required but not enabled on the device")
```

Findings:

- **The 10-bit path is proven at the plane level**: a hardware HEVC Main10 decode into `'x420'` imports as `R16Unorm` + `RG16Unorm` and renders with full 10-bit precision (max error 0.50 of a 10-bit code; the pattern uses the low two bits). [V-run]
- **It needs `Features::TEXTURE_FORMAT_16BIT_NORM` on the guest's device**, decided when the device is requested. Without it the import is a validation error, not a crash. [V-run]
- Transfer function (PQ, HLG), gamut conversion and HDR presentation were not part of this; only the sample values are proven to arrive intact. [I]

### 3.4 Step d: the two alternatives (`alternatives`)

```
-- single NV12 texture
  adapter.features().contains(... TEXTURE_FORMAT_NV12 ...) = false
  request_device with the feature: refused: adapter lacks features: ... TEXTURE_FORMAT_NV12 ...
  create_texture: panicked=false error=Some("Validation Error ... Texture format NV12 can't be used due to missing features ...")
  create_texture_from_hal: panicked=false error=Some("Validation Error ... In Device::create_texture_from_hal, label = 'multiplanar' ... Texture format NV12 can't be used due to missing features ...")

-- single P010 texture
  adapter.features().contains(... TEXTURE_FORMAT_P010 ...) = false
  (same three results)

-- Features::EXTERNAL_TEXTURE
  adapter.features().contains(EXTERNAL_TEXTURE) = true
  create_external_texture on a device without the feature: Some("Validation Error ... In Device::create_external_texture ... EXTERNAL_TEXTURE ... are required but not enabled on the device")
  device with EXTERNAL_TEXTURE: OK

-- ExternalTexture over decoded NV12 (R8 + RG8) (textureSampleBaseClampToEdge)
  validation error: None; uncaptured errors: 0
  RGB vs CPU-read samples: n=1105920 max_err=0.50 mean_err=0.166 over2=0
  PASS

-- ExternalTexture over decoded NV12 (R8 + RG8) (textureLoad + textureDimensions)
  validation error: None; uncaptured errors: 0
  RGB vs CPU-read samples: n=1105920 max_err=0.50 mean_err=0.166 over2=0
  PASS

-- ExternalTexture over P010 planes (R16 + RG16), format Nv12 (textureSampleBaseClampToEdge)
  validation error: None; uncaptured errors: 0
  RGB vs CPU-read samples: n=1105920 max_err=0.50 mean_err=0.169 over2=0
  PASS
```

| Alternative | Result on Metal, wgpu 29.0.4 |
|---|---|
| One `TextureFormat::NV12` (or `P010`) texture with `Plane0` / `Plane1` views | **Does not work.** The adapter lacks the feature; with or without it, creation is a validation error. [UNSUPPORTED, see Verification] [V-run] The source says the same and is unchanged in 30.0.1. [V-hdr] section 2 |
| `ExternalTexture` (`texture_external` in WGSL) over the two imported plane textures, format `Nv12` | **Works**, with `textureSampleBaseClampToEdge` and with `textureLoad` + `textureDimensions`. The YCbCr-to-RGB conversion is the caller's 4x4 matrix. [V-run] |
| `ExternalTexture` with `R16Unorm` + `RG16Unorm` planes, still format `Nv12`, rendered to `Rgb10a2Unorm` | **Works**, 10-bit exact, once the matrix carries the 65535/64 scale. [V-run] |
| Two plain plane textures and the guest's own shader | **Works** (3.1, 3.3). [V-run] |

The matrix used (column-major, applied to the raw sampled values; `yuv_matrix` in `src/bin/alternatives.rs`): with `ay = scale / y_range`, `ac = scale / c_range`, `oy = -y_off / y_range`, `oc = -c_off / c_range`, the columns are `(ay, ay, ay, 0)`, `(0, -0.18732427 ac, 1.8556 ac, 0)`, `(1.5748 ac, -0.46812427 ac, 0, 0)`, `(oy + 1.5748 oc, oy - 0.65544854 oc, oy + 1.8556 oc, 1)`. For 8-bit: scale 255, offsets 16 and 128, ranges 219 and 224. For 10-bit in 16: scale 65535/64, offsets 64 and 512, ranges 876 and 896. With this matrix and identity gamut and transfer parameters the output matched to 0.50. [V-run]

The color path of `ExternalTexture` was therefore correct for BT.709 limited range in this version. Non-identity transfer functions, gamut matrices, and `sample_transform` / `load_transform` other than identity were not exercised. [I]

### 3.5 Step e: lifetime (`lifetime`)

**A. What keeps the IOSurface alive.**

```
== A. who keeps the IOSurface alive
  pixel buffer alive, no texture:         retainCount=1 useCount=1 isInUse=true
  + 2 MTLTextures over its planes:        retainCount=3 useCount=1 isInUse=true
  CVPixelBuffer released (its retainCount was 1): retainCount=2 useCount=0 isInUse=false
  IOSurfaceLookup(19) after release: found
  textures still render pattern seed: Some(5) (expected Some(5))
  one MTLTexture released:                retainCount=1 useCount=0 isInUse=false
  both MTLTextures released: IOSurfaceLookup(19) = NULL (surface destroyed)
```

- Each `MTLTexture` created with `newTextureWithDescriptor:iosurface:plane:` **retains** the IOSurface (retain count +1 per texture). The memory stays valid for as long as a texture exists, with no pixel buffer at all. [V-run]
- The `MTLTexture` does **not** take a use count. The `CVPixelBuffer` holds exactly one; when it is released the surface reads `useCount=0 isInUse=false` while two textures still sample it. [V-run]
- So memory safety is automatic; **content** safety is not.

**B. Does the decoder's pool recycle a surface a live texture samples?** A real `VTDecompressionSession`, 24 key frames each with different content; frame 0 is imported, its `CVPixelBuffer` is released (or not), then frames 1..23 are decoded and released at once.

```
== B. decoder pool recycling, host holds: Nothing
  frame 0 decoded into iosurface_id=24: retainCount=1 useCount=1 isInUse=true
  textures created:                        retainCount=3 useCount=1 isInUse=true
  texture shows seed Some(0)
  after releasing the CVPixelBuffer: retainCount=3 useCount=0 isInUse=false
  decoded frames 1..23: surface ids used = [24]
  surface 24 handed out again while the texture is alive: YES, first at frame 1
  the texture imported for frame 0 now shows seed Some(23)

== B. decoder pool recycling, host holds: UseCount
  after releasing the CVPixelBuffer: retainCount=3 useCount=1 isInUse=true
  decoded frames 1..23: surface ids used = [110]
  surface 24 handed out again while the texture is alive: no
  the texture imported for frame 0 now shows seed Some(0)
  after IOSurfaceDecrementUseCount: surface 24 handed out again: YES, at frame 1

== B. decoder pool recycling, host holds: PixelBuffer
  decoded frames 1..23: surface ids used = [110]
  surface 24 handed out again while the texture is alive: no
  the texture imported for frame 0 now shows seed Some(0)

== B. decoder pool recycling, host holds: CvMetalTexture
  textures created:                        retainCount=5 useCount=3 isInUse=true
  after releasing the CVPixelBuffer: retainCount=5 useCount=2 isInUse=true
  decoded frames 1..23: surface ids used = [110]
  surface 24 handed out again while the texture is alive: no
  the texture imported for frame 0 now shows seed Some(0)

== B. decoder pool recycling, host holds: CacheMtlTextureOnly
  textures created:                        retainCount=5 useCount=3 isInUse=true
  CVMetalTextures released, cache flushed: retainCount=5 useCount=1 isInUse=true
  after releasing the CVPixelBuffer: retainCount=5 useCount=0 isInUse=false
  decoded frames 1..23: surface ids used = [24]
  surface 24 handed out again while the texture is alive: YES, first at frame 1
  the texture imported for frame 0 now shows seed Some(23)
```

| The host holds, after import | Surface reused by the decoder while the texture lives | Texture content afterwards |
|---|---|---|
| nothing (only the `MTLTexture`s) | **yes, at the very next decode** | **frame 23's pixels** |
| `IOSurfaceIncrementUseCount` | no; decoder allocates another surface | frame 0; reused again right after the decrement |
| the `CVPixelBuffer` (a retain) | no | frame 0 |
| the `CVMetalTexture` objects from the texture cache | no (each holds one use count: 1 -> 3 for two planes) | frame 0 |
| only the `MTLTexture`s that came from the cache, `CVMetalTexture`s released | **yes** | **frame 23's pixels** |

All [V-run]. The hazard apple.md describes from Apple's talk is reproduced: without a hold, content changes under a live, valid texture. The three holds that the documentation names all work. An `MTLTexture` obtained from the cache is no safer than one made directly; the `CVMetalTexture` is the object that carries the hold, as the header says (1.1).

**C. When does wgpu let go of the imported texture?** A dealloc hook (an associated object on the `MTLTexture`) records when the last reference goes; a heavy pass (400 full-screen 4K draws sampling the planes) keeps the GPU busy for several milliseconds after `submit` returns.

```
== C. wgpu release order, case Drop
        1.345 ms  queue.submit returned (400 full-screen 4K draws sampling the planes)
        1.348 ms  guest-side handles dropped (texture, views, bind group); dealloc hook fired so far: false
        1.349 ms  device.poll(Poll) returned; hook fired: false
       10.877 ms  MTLTexture dealloc hook: plane 0
       10.889 ms  on_submitted_work_done callback
       10.890 ms  device.poll(Wait) returned; hook fired: true

== C. wgpu release order, case Destroy
        1.344 ms  texture.destroy() called on both planes
        1.345 ms  guest-side handles dropped (texture, views, bind group); dealloc hook fired so far: false
        1.345 ms  device.poll(Poll) returned; hook fired: false
       10.949 ms  MTLTexture dealloc hook: plane 0
       10.959 ms  on_submitted_work_done callback

== C. wgpu release order, case NeverSubmitted
        1.347 ms  MTLTexture dealloc hook: plane 0
        1.350 ms  guest-side handles dropped (texture, views, bind group); dealloc hook fired so far: true

== C. wgpu release order, case BindGroupKept
        1.060 ms  queue.submit returned (400 full-screen 4K draws sampling the planes)
        1.062 ms  guest-side handles dropped (texture, views; bind group KEPT); dealloc hook fired so far: false
        5.952 ms  on_submitted_work_done callback
        5.955 ms  device.poll(Wait) returned; hook fired: false
        5.964 ms  MTLTexture dealloc hook: plane 0
        5.968 ms  bind group dropped + poll; hook fired: true
```

- After a submission that samples it, the `MTLTexture` outlives every user-side handle: dropping the `wgpu::Texture`, its views and the bind group, or calling `destroy()`, releases nothing until the GPU has finished **and** the device is next polled (or the next `submit` runs). The release then happens just before the `on_submitted_work_done` callback of that submission, in the same poll. [V-run]; mechanism [V-hdr] section 2
- A texture that no submission used is released at once. [V-run]
- **`on_submitted_work_done` alone is not a sufficient signal.** If the guest keeps a bind group, the texture stays alive (and sampleable by a later submission) after the callback has fired. A host that released the frame on the callback would hand the surface back to the decoder while the guest can still draw with it. [V-run]

**The rule, and a host implementation of it that was run.**

> A decoded frame's IOSurface must stay marked in use (hold the `CVPixelBuffer`, or an
> `IOSurfaceIncrementUseCount`, or the `CVMetalTexture`) from import until the GPU work that
> samples it has completed. With wgpu, "completed" must mean "wgpu has dropped its last
> reference to the imported `MTLTexture`", not "the guest closed the frame" and not
> "the next `on_submitted_work_done` fired".

```
== C. host rule: IOSurfaceIncrementUseCount at import, decrement when the MTLTexture dies
       56.160 ms  frame 0 imported from surface 24, CVPixelBuffer released
       56.245 ms  queue.submit returned
       56.247 ms  guest dropped texture, views and bind group
       69.574 ms  after submit, before the device is polled: decoded frames 1..11; surface 24 handed out again: no
       69.593 ms  MTLTexture dealloc hook: plane 0 (use count returned)
       69.600 ms  MTLTexture dealloc hook: plane 1 (use count returned)
       69.602 ms  on_submitted_work_done callback
       69.604 ms  device.poll(Wait) returned; hooks fired: [true, true]
       70.713 ms  after completion: decoded frames 1..11; surface 24 handed out again: YES at frame 1
       84.360 ms  the 4K target shows frame 0 (seed 0): max_err=0.50
```

Here the host takes one use count per plane texture at import and gives it back from the texture's deallocation. The guest closes the frame and drops every handle straight after `submit`; eleven more frames are decoded before the device is polled and none lands in surface 24; the pass's output is frame 0; after the poll the surface returns to the pool and is reused at once. [V-run]

How the host learns completion, then:

- On wgpu 29.0.4 the hal texture has no drop hook, so the options are an Objective-C associated object on the `MTLTexture` whose `-dealloc` runs the release (what the spike does, [V-run]), or a weak reference to the `MTLTexture` checked after each device poll [I].
- On wgpu 30 the same thing is a first-class parameter: `texture_from_raw(..., drop_callback)` [V-hdr] section 2. Whether its callback fires at the same moment as the dealloc measured here was not run. [I]
- Release is driven by the device being polled or submitted to. The sibling host polls every live device from the guest's `wasmer_wgpu_poll` / `wasmer_wgpu_wait` imports [V-hdr] `WEBGPU:src/host/shim.rs:69-88`, and each `submit` also triages. A guest that imports frames and then stops submitting and polling keeps those surfaces pinned; the media host needs its own bound on frames in flight for that case. [I]
- The use-count calls cost nothing measurable: under 0.1 microseconds for an increment plus a decrement (3.6). [V-run]

### 3.6 Step f: cost (`cost`)

600 iterations per row, after 16 warm-up iterations, cycling over a pool of 8 distinct IOSurface-backed NV12 buffers. "call" columns are wall time inside the calls on the calling thread. After every iteration the device is polled until idle (outside the timed region, except in the "+ wait" rows) so 600 uploads' staging memory never accumulates. "cpu/frame" is process CPU time (user + system, all threads, `getrusage`) over the whole loop divided by 600: it includes work pushed to other threads of the process, and excludes the GPU and other processes.

The machine was busy with other probes (load average 11 to 19). Two runs agreed closely and are shown; a third, taken at the peak, had the same import figures but 4K upload outliers up to 45 ms, and is not used.

1920x1080 (microseconds; run 1 / run 2):

| Operation | call mean | call median | call p95 | cpu/frame |
|---|---|---|---|---|
| **import**: 2 `MTLTexture` + 2 wgpu textures + 2 views, then drop | 5.4 / 5.0 | 4.9 / 4.9 | 6.0 / 5.5 | 5.4 / 5.1 |
| of which the two `newTextureWithDescriptor:iosurface:plane:` | 4.6 / 4.3 | 4.1 / 4.2 | 6.1 / 4.6 | 4.6 / 4.3 |
| `IOSurfaceIncrementUseCount` + `Decrement` pair | <0.1 | <0.1 | <0.1 | 0.1 |
| import via `CVMetalTextureCache` (+ wgpu wrap, drop, flush) | 2.3 / 2.0 | 2.2 / 2.0 | 2.3 / 2.1 | 2.3 / 2.1 |
| lock + copy both planes out of the IOSurface (CPU) | 61.6 / 61.4 | 58.7 / 59.6 | 72.5 / 69.4 | 61.3 / 61.1 |
| **upload**: 2x `queue.write_texture` + `submit([])` | 441.9 / 438.1 | 406.7 / 428.5 | 696.1 / 650.1 | 558.9 / 544.4 |
| import + bind group + draw + submit | 84.3 / 37.8 | 77.9 / 28.5 | 130.4 / 105.3 | 274.1 / 195.6 |
| upload + draw + submit | 508.1 / 489.9 | 481.9 / 462.6 | 682.7 / 708.2 | 715.4 / 646.1 |
| import + bind group + draw + submit + wait for GPU | 1366.7 / 1348.6 | 1363.0 / 1324.9 | 1431.6 / 1471.6 | 294.6 / 293.0 |
| upload + draw + submit + wait for GPU | 1731.3 / 1829.9 | 1704.6 / 1751.2 | 1977.2 / 2195.1 | 656.8 / 683.8 |

3840x2160 (microseconds; run 1 / run 2):

| Operation | call mean | call median | call p95 | cpu/frame |
|---|---|---|---|---|
| **import**: 2 `MTLTexture` + 2 wgpu textures + 2 views, then drop | 4.8 / 4.8 | 4.7 / 4.7 | 5.2 / 5.7 | 4.8 / 4.9 |
| of which the two `newTextureWithDescriptor:iosurface:plane:` | 4.3 / 4.4 | 4.0 / 4.1 | 5.4 / 5.2 | 4.4 / 4.4 |
| import via `CVMetalTextureCache` (+ wgpu wrap, drop, flush) | 1.9 / 1.9 | 1.9 / 1.9 | 2.0 / 2.1 | 2.0 / 2.0 |
| lock + copy both planes out of the IOSurface (CPU) | 230.0 / 228.7 | 223.2 / 222.4 | 261.9 / 267.0 | 228.9 / 227.6 |
| **upload**: 2x `queue.write_texture` + `submit([])` | 1290.0 / 1231.5 | 1226.5 / 1185.6 | 1789.2 / 1647.6 | 1515.1 / 1429.0 |
| import + bind group + draw + submit | 77.5 / 52.9 | 67.9 / 45.0 | 148.7 / 108.6 | 389.7 / 323.9 |
| upload + draw + submit | 1269.4 / 1167.6 | 1228.0 / 1139.0 | 1623.0 / 1479.0 | 1520.2 / 1410.2 |
| import + bind group + draw + submit + wait for GPU | 1371.8 / 1473.6 | 1328.8 / 1311.7 | 1470.1 / 2618.2 | 335.8 / 351.8 |
| upload + draw + submit + wait for GPU | 2923.3 / 2877.8 | 2694.8 / 2587.3 | 4151.1 / 4245.2 | 1750.3 / 1572.9 |

Verbatim rows the table rests on (run 2):

```
=== 1920x1080 NV12, 600 iterations per row, pool of 8 IOSurfaces
import: 2 MTLTexture + 2 wgpu texture + 2 views, then drop           5.0       4.9       5.5      10.4        5.1
upload: 2x queue.write_texture + submit([])                        438.1     428.5     650.1     898.4      544.4
=== 3840x2160 NV12, 600 iterations per row, pool of 8 IOSurfaces
import: 2 MTLTexture + 2 wgpu texture + 2 views, then drop           4.8       4.7       5.7       7.2        4.9
upload: 2x queue.write_texture + submit([])                       1231.5    1185.6    1647.6    1970.7     1429.0
check: last frame (seed 7) rendered with max_err=0.50
```

Findings, all [V-run]:

- **Import is about 5 microseconds per frame and does not depend on resolution** (4.8 to 5.4 mean at both sizes). Nearly all of it is the two Metal calls; the wgpu wrapping and views add under 1 microsecond.
- **Upload is about 0.44 ms at 1080p and 1.2 to 1.3 ms at 2160p in the call, and 0.55 ms / 1.4 to 1.5 ms of process CPU per frame.** That is roughly 90x and 260x the import.
- With the draw included, CPU per frame falls from about 0.65 to 0.72 ms to 0.20 to 0.27 ms at 1080p, and from 1.4 to 1.5 ms to 0.32 to 0.39 ms at 2160p. At 60 frames per second that is about **2.7% of a core saved at 1080p and about 6.6% at 2160p**. The 1080p figure agrees with the "plane upload ~3%" in Nauta's own measurements quoted in apple.md section 1. [UNSUPPORTED, see Verification]
- The "+ wait for GPU" rows show the import path at about 1.3 ms per frame at either size, which is the floor of submit-and-wait on this machine, and the upload path growing with size (1.7 ms, 2.9 ms).
- The `CVMetalTextureCache` route measured faster (about 2 microseconds) because the cache returned the same textures for the same 8 buffers. With a decoder pool that keeps a small set of surfaces that is the realistic case, but the cache also holds a use count on a surface until it is flushed or ages out. [REFUTED, see Verification] [V-run] for the timing and the use count; the pool-size remark is [I]
- Not measured: the present path's copy from the IOSurface into guest memory and the sibling host's staged upload (`WEBGPU:src/host/upload.rs`) instead of plain `write_texture`. The "lock + copy" row (61 and 229 microseconds) is the host-side copy the present path makes when the planes are not contiguous. The comparison above is therefore against a lower bound of the present path's cost.

## 4. What must change in the WebGPU sibling host

Read: `WEBGPU:src/host/{texture.rs,bind.rs,upload.rs,table.rs,queue.rs,convert.rs,shim.rs,mod.rs}`, `WEBGPU:README.md`, `WEBGPU:Cargo.toml`, `WEBGPU:src/ctx.rs`. Nothing there was executed.

Where it stands today:

- wgpu `29.0.4`, features `std, parking_lot, wgsl, metal, vulkan, dx12`; `objc2 = "0.6"` on Apple targets; no objc2-metal or IOSurface dependency of its own. [V-hdr] `WEBGPU:Cargo.toml:52-58, 68-70`
- External textures are refused in two places: the bind group layout (`"external texture bindings are not supported"`) and the bind group (`"External texture bindings are not supported."`). [V-hdr] `WEBGPU:src/host/bind.rs:88-89, 171-175`
- The reason given is the C API, not the backend: "webgpu.h declares the type but has no function that creates one, so these can only ever see invalid handles", and the table's `ExternalTexture(())` variant is never constructed. [V-hdr] `WEBGPU:src/host/texture.rs:359-373`; `WEBGPU:src/host/table.rs:88-90`. README: "External textures are the exception: neither host provides them yet." [V-hdr] `WEBGPU:README.md:224-225, 233`
- Devices are requested with the features the guest asked for plus `implicit_features()`, which is `IMMEDIATES` only; `experimental_features` disabled. [V-hdr] `WEBGPU:src/host/shim.rs:175-201`; `WEBGPU:src/host/convert.rs:77-81`
- Every guest texture is a `TextureState { texture, device, usage, accounted, gpu_memory }` behind `Object::Texture`, inserted with `self.insert(Object::Texture(..), self.instance_of(device))`. `TextureState::from_surface` already exists for a texture the host made itself, with zero bytes charged. [V-hdr] `WEBGPU:src/host/texture.rs:16-42, 137-146`; used at `WEBGPU:src/host/surface.rs:487`
- Budgets: `create_texture` estimates bytes and refuses beyond `max_gpu_memory_bytes`; large `write_texture` calls go through reusable staging buffers that are **not** charged to that budget and are capped at 64 MiB per guest, dropped after 2 s idle. [V-hdr] `WEBGPU:src/host/texture.rs:71-87, 122-138`; `WEBGPU:src/host/upload.rs:15-19, 31-41`; `WEBGPU:src/ctx.rs:18-30`
- The `Host` (handle table, devices) is per guest process and private to the crate (`pub(crate)`), reached through `Host::for_memory`. [V-hdr] `WEBGPU:src/host/mod.rs:103-110`

What a "media frame -> texture" import needs (the mechanics are [V-run] in section 3; the placement in this code base is [I]):

1. **A new entry point.** `webgpu.h` has no call that takes a native frame, so this is an extension: either a new import in the `wasmer_webgpu_v0` shim family (next to `wasmer_wgpu_*` in `WEBGPU:src/host/shim.rs`) or a public Rust function on `WebGpuCtx` that the media host calls. It takes a guest device handle and a media frame, and returns texture handles. Because `Host` is crate-private, the cross-crate form needs a new public surface: at least "give me the raw `MTLDevice` of this guest device" and "insert this hal texture into this guest's table and return a handle".
2. **Table entries.** One `Object::Texture(Arc<TextureState>)` per plane, created like `TextureState::from_surface` (host-made, zero bytes accounted), with `usage = TextureBinding` (optionally `| CopySrc`; both worked in 3.1), inserted under `instance_of(device)`. The guest then uses ordinary `wgpuTextureCreateView`, ordinary texture bindings and its own shader. `bind.rs` needs no change for this form, and `wgpuTextureDestroy` -> `texture.destroy()` is safe (3.5 C).
3. **Optionally, real external textures.** Replace `ExternalTexture(())` with a state holding a `wgpu::ExternalTexture` (and its plane views); map `external_texture_binding_layout` to `wgpu::BindingType::ExternalTexture` and `external_texture_binding_entry` to `wgpu::BindingResource::ExternalTexture` in `bind.rs` where the two refusals are now; add the import that creates one. Works on Metal (3.4) and, per wgpu's own list, DX12; not Vulkan or GL. [V-hdr] section 2
4. **Feature flags, fixed at device creation.** Plane textures for NV12 need none (R8Unorm, Rg8Unorm are core). P010 needs `Features::TEXTURE_FORMAT_16BIT_NORM`, and external textures need `Features::EXTERNAL_TEXTURE`. A guest cannot ask for either (neither has a `WGPUFeatureName`) [REFUTED, see Verification], so the host must add them in `implicit_features()` whenever the adapter has them, as it does for `IMMEDIATES`. A device created before that change cannot import P010. [V-run] for the requirement (3.3, 3.4)
5. **Cargo.** `objc2-metal = { version = "0.3.2", features = ["objc2-io-surface"] }` and `objc2-io-surface` under `cfg(target_vendor = "apple")`; `wgpu::hal` is already reachable with the current feature set (the spike uses the same one). [V-run]
6. **Frame lifetime.** The import must attach the hold on the IOSurface to the imported `MTLTexture`'s own lifetime (associated object on 29; `drop_callback` after a move to wgpu 30), not to the guest handle and not to `on_submitted_work_done` (3.5).
7. **Validation the host owns.** Format and plane size must come from the IOSurface and the buffer's pixel format, never from the guest, because neither Metal nor wgpu checks them (3.2). The frame and the device must belong to the same guest.
8. **Budget and limits.**
   - `max_gpu_memory_bytes`: an imported frame's memory belongs to the decoder's pool. Charging it in the WebGPU host would double count if the media host has its own cap, and not charging it anywhere lets a guest pin unbounded decoder surfaces by importing and never releasing. The cap belongs in the media host, as a bound on frames alive (decoded or imported).
   - `max_objects`: each import costs 2 handles plus the views the guest makes; the table already counts them.
   - The upload code (`upload.rs`, `StagingBudget`) is **not touched**: an import never calls `write_texture`. Its staging buffers simply stop being used for video and are trimmed after 2 s.
   - `texture_bytes` is not called for host-made textures.
9. **Other backends.** With the `dawn` feature the import is Dawn's `SharedTextureMemoryIOSurface`, not this path (apple.md 6.3); in a browser it is `importExternalTexture` or `copyExternalImageToTexture` of a `VideoFrame`. Neither was run here. The guest-visible import should therefore be defined so that all three can implement it (see Implications 3).

## Implications for the wasmer-media design

1. **CONFIRMS apple.md 6.2 and implication 6; closes its open question 4.** The chain IOSurface -> two `MTLTexture`s -> `texture_from_raw` -> `create_texture_from_hal` -> views -> shader runs correctly on wgpu 29.0.4 with real VideoToolbox output, passes wgpu-core validation with `TEXTURE_BINDING`, and is bit-exact against the buffer (3.1). The macOS zero-copy design can be built on the dependency the sibling host already pins. No wgpu upgrade and no patch is needed for 8-bit.
2. **CORRECTS apple.md 6.2 on 10-bit.** apple.md says wgpu 29 has "no 10-bit external texture format" and "P010 would need two ordinary R16Unorm/Rg16Unorm textures and conversion in the application's shader". Plane textures do work (3.3), but so does `ExternalTexture` with `R16Unorm`/`Rg16Unorm` planes under `ExternalTextureFormat::Nv12`, because wgpu-core checks only the component count; the bit-depth scale goes into the conversion matrix (3.4). Either way the guest's device must carry `TEXTURE_FORMAT_16BIT_NORM`, which the sibling host does not enable today (section 4, item 4). apple.md's inference that R16/RG16 are the right Metal formats for `'x420'` is now [V-run].
3. **EXTENDS: make "plane textures" the portable import, and external texture an optional second form.** [UNSUPPORTED, see Verification] Three shapes were tried: a single NV12/P010 texture (impossible on Metal in wgpu 29 and 30, section 2 and 3.4), external texture (works on Metal; wgpu lists only Metal and DX12), and one ordinary texture per plane (works; needs no feature for 8-bit). The media ABI should let a guest ask for "the planes of this frame as textures on this device" plus the frame's format, matrix, range and bit depth, and treat `texture_external` as a convenience where the backend has it. A design that depends on `TextureFormat::NV12` views would not run on macOS.
4. **EXTENDS implication 7 with a concrete, tested rule.** A Metal texture keeps the IOSurface's memory alive but does not stop the decoder reusing it; the next decode overwrote a surface a live texture was sampling (3.5 B). The host must hold a use count (or the pixel buffer, or the `CVMetalTexture`) from import until wgpu drops its last reference to the imported `MTLTexture`. Tie the release to that texture's deallocation: an associated object on wgpu 29 (run, 3.5 C), `texture_from_raw`'s `drop_callback` on wgpu 30 (read, not run).
5. **CORRECTS the mechanism implied by apple.md implication 7 and this task's own framing: `on_submitted_work_done` is not the completion signal to use.** wgpu already defers the release of a submitted texture until the GPU is done, including after `destroy()`, and releases it just before that callback. But a guest that keeps a bind group keeps the texture usable after the callback has fired (3.5 C, case BindGroupKept). Releasing on the callback would be a use-after-recycle. The callback is still useful to a guest as "my frame has been drawn".
6. **EXTENDS: `VideoFrame.close()` after import is cheap and safe to define as "does not wait".** With the hold attached to the texture, the guest may close the media frame immediately after import; the pixels stay valid for exactly as long as wgpu can sample them, and the surface returns to the decoder's pool at the first device poll or submit after the GPU finishes (3.5, last listing). The contract between the two hosts is therefore one-directional: the media host hands over a frame plus a release closure; the WebGPU host guarantees to run it.
7. **EXTENDS: the media host needs its own cap on frames alive.** Imported frames pin decoder surfaces until the guest's GPU work completes and its device is polled. A guest that imports and stalls starves the decoder's pool or makes it grow (the decoder allocated a fresh surface whenever the old one was held, 3.5 B). [UNSUPPORTED, see Verification] Bound decoded-plus-imported frames per decoder in the media host, and do not rely on the WebGPU host's `max_gpu_memory_bytes`, which does not see these surfaces (section 4, item 8).
8. **EXTENDS: the import must not trust the guest for geometry or format.** Metal and wgpu both accepted a wrong pixel format and a texture larger than the plane, silently, even under Metal's validation layer (3.2). The host derives plane count, size and format from the `CVPixelBuffer` / IOSurface. This is a security property of the import, not a convenience.
9. **EXTENDS: descriptor choices are now pinned.** `MTLTextureUsageShaderRead`, storage mode Shared (Managed is deprecated in the macOS 27 SDK; Private fails Metal validation), plane 0 at the plane's size as R8/R16, plane 1 at the plane's size as RG8/RG16; wgpu usage `TEXTURE_BINDING` (`COPY_SRC` also works) (3.1 to 3.3). `kCVPixelBufferMetalCompatibilityKey` was not needed on this OS but should be set anyway (3.1).
10. **CONFIRMS and quantifies apple.md implication 5 ("frames are host handles, not bytes").** Import costs about 5 microseconds per frame at any size; uploading the planes costs 0.44 ms at 1080p and 1.2 to 1.3 ms at 2160p in the call, and the whole frame's CPU drops by about 2.7% of a core at 1080p60 and 6.6% at 2160p60 (3.6). The benefit grows with resolution while the import cost does not, so 4K and HDR are where this matters most.
11. **EXTENDS: the WebGPU sibling host needs four specific changes**, none of them in its upload or limits code: a public or shim-level import entry point; table entries made like its surface textures; `TEXTURE_FORMAT_16BIT_NORM` (and `EXTERNAL_TEXTURE`, if that form is offered) added to its implicit device features; and the `objc2-metal` `objc2-io-surface` feature in its manifest (section 4). Its README statement that external textures are missing natively is a statement about its C surface; the wgpu backend it pins can do them on Metal.
12. **EXTENDS: a move to wgpu 30 would simplify the lifetime code but is not required.** 30.0.1 adds the drop callback to the Metal `texture_from_raw`; it does not add NV12/P010 formats on Metal (section 2). The sibling host's stated reason for staying on 29 is a js-sys constraint (`WEBGPU:Cargo.toml:49-51`), so the 29 route (associated object) is the one to build first.

## Still open

1. **Other machines and systems.** Everything marked [V-run] is one chip (M5 Max) and one OS (macOS 27.0). Intel Macs with discrete or multiple GPUs (where the decoder's GPU and wgpu's device may differ, and where Managed storage means something), older macOS, and iOS were not run. The `MTLDevice` identity question does not arise on Apple silicon. [UNSUPPORTED, see Verification]
2. **wgpu 30.** The `drop_callback` path was read, not run; whether it fires at the same point as the dealloc measured on 29 is unverified.
3. **Dawn backend and the browser host.** `SharedTextureMemoryIOSurface` with `BeginAccess`/`EndAccess`, and `importExternalTexture` from a `VideoFrame`, were not run. The guest-visible import has to be checked against both before it is frozen.
4. **Real picture content and chroma siting.** The pattern is flat blocks and the comparison skips block edges, so chroma sample position, the linear filter across chroma edges, and codec ringing were deliberately excluded. Correctness of chroma upsampling (left-sited 4:2:0 versus the centre-sited result of a plain bilinear sample) on real video was not tested.
5. **Formats beyond `'420v'` and `'x420'`.** Full-range (`'420f'`, `'xf20'`), 4:2:2 and 4:4:4 biplanar, `'v0a8'` (alpha as a third plane), and the lossless/lossy compressed formats were not run. Only BT.709 limited range was checked; BT.601, BT.2020, PQ/HLG transfer, gamut conversion and HDR presentation through the swap chain remain untested.
6. **Clean aperture and cropping.** A 1080-line H.264 stream decoded into a buffer reporting 1920x1080; streams whose coded size differs from the visible size (clean rect, padding rows inside the IOSurface plane) were not examined. The import needs the visible rectangle as well as the plane size.
7. **What an oversized texture reads.** A texture declared larger than the IOSurface plane was accepted and sampled; whether the reads stay inside the surface's allocation or reach other memory was not determined. The host-side check in Implications 8 makes the question moot for a correct host, but it bounds how bad a host bug would be.
8. **Decoder behaviour under sustained holds.** With one surface held the decoder allocated another. How large the pool grows when a guest holds many frames, whether `VTDecompressionSession` ever blocks or fails instead, and the interaction with asynchronous decode and a reorder queue were not measured.
9. **Cross-process hand-off.** If the media host is ever moved out of the process that owns the wgpu device, the IOSurface must travel by Mach port (which itself holds a use count, 1.2). Not run.
10. **Cost under realistic pacing.** The cost figures are back-to-back iterations on a loaded machine, against plain `write_texture` rather than the sibling host's staged upload and without the guest-memory copy. A paced 60 fps measurement inside the real host, with power as well as CPU, would give the number that matters for the product.
11. **Threading.** All imports and releases here ran on one thread. The dealloc hook runs on whichever thread polls or submits; `IOSurfaceDecrementUseCount` and `CFRelease` from an arbitrary thread are assumed safe, not verified against documentation.

## Verification (independent pass)

Done 2026-11-11 by a second reviewer whose brief was to refute this report. Same machine
(macOS 27.0 build 26A428, Apple M5 Max, rustc 1.95.0). Everything tagged **[V-run]** below
was observed here and holds for this OS and chip only. The text above is unchanged except
for eight inline markers (`[REFUTED, see Verification]` twice, `[UNSUPPORTED, see Verification]`
six times).

**Verdict in one paragraph.** The report's central results reproduce: all five probes build
from the committed sources with the committed lockfile and print what the report quotes, and
all 48 `file:line` citations that were opened say what the report says they say. Two
statements are wrong (who holds the texture cache's use count; whether a guest has a feature
name for 16-bit formats), six are not established by the evidence, and the cost figures are
quoted more precisely than they repeat. Three extra probes written for this pass extend the
report: the missing size/format check is worse than described (a 16384x16384 texture over a
3 MB surface is accepted, on real decoder output, with validation on), reads past the plane
return nonzero and unstable data, and `queue.submit` alone does release a finished texture.

### How this pass was run

Copy of the probe directory, build outputs and captured outputs:
`$SCRATCH/vt/verify-zero-copy/`
(`proj/` is the copy; `*.out` beside it are the captures). No file in the repository other
than this report was changed.

```
cp -R <repo>/docs/research/wasmer-media-2026-11-11/videotoolbox/probes/zero-copy proj
cd proj && cargo build --release --locked --offline        # Finished in 15.18s, Cargo.lock unchanged
MTL_DEBUG_LAYER=1 MTL_SHADER_VALIDATION=1 ./target/release/chain
MTL_DEBUG_LAYER=1 ./target/release/alternatives
./target/release/lifetime
./target/release/cost                                       # twice; 12.8 s wall for the timed one
MTL_DEBUG_LAYER=1 ./target/release/modes <storage> <usage> <shape>   # 12 cases
./target/release/modes <storage> <usage> <shape>                     # the same 12, layer off
```

The original five binaries were run before anything in the copy was edited. Afterwards one
extra binary was added **in the scratch copy only**
(`.../verify-zero-copy/proj/src/bin/extra.rs`, plus a five-line switch in the scratch copy of
`vt_helper.m` that adds `kIOSurfacePixelSizeCastingAllowed = NO` to the IOSurface properties):
`extra cast <filled|decoded> <cast|nocast> <shape>`, `extra oversize <seed>`,
`extra oversize-markers`, `extra cache`, `extra release`.

### Reproduced

| Probe | Matches the report | Note |
|---|---|---|
| `chain` (6 cases) | yes | Every PASS line, every `max_err=0.50`, both `hardware decoder=true`, all `plane bytes ... mismatches: plane0=0 plane1=0`, `wgpu uncaptured errors: 0   overall: PASS`. Encoder output is not identical run to run: `sample[3]=6709 bytes` here against 6376, case 4 `differing=0` against 4, case 6 `differing=1985` against 2031. None of that touches a claim. |
| `alternatives` | yes, line for line | The report shortens the error strings with `...`; the full strings say the same. |
| `lifetime` A, B (5 holds), C (4 cases + rule) | yes | Same counts (`retainCount`, `useCount`, `isInUse`) in every line; same reuse verdicts; same event order in C. Times differ by about 1 ms or less. The report's listing for case Destroy drops its first and last lines without saying so (`queue.submit returned ...`, `device.poll(Wait) returned; hook fired: true`). |
| `modes`, 12 cases x 2 | yes, exactly | Same two aborts with the same text; same `max_err` and `over2` in every RESULT line. |
| `cost` | in magnitude, not to the digit | See "Cost figures" below. |

Verbatim from this pass (`chain`, `lifetime`):

```
[2] VTDecompressionSession output, H.264 -> '420v', MetalCompatibility key set
  hardware encoder=true hardware decoder=true sample[3]=6709 bytes
  decoded-nv12: plane bytes GPU-vs-CPU mismatches: plane0=0 plane1=0
  decoded-nv12: RGB vs CPU-read samples: n=1105920 max_err=0.50 mean_err=0.171 over2=0
[6] VTDecompressionSession output, HEVC Main10 -> 'x420'
  hardware encoder=true hardware decoder=true sample[2]=6224 bytes
  decoded-p010: RGB vs CPU-read samples: n=1105920 max_err=0.50 mean_err=0.168 over2=0
wgpu uncaptured errors: 0   overall: PASS
== B. decoder pool recycling, host holds: Nothing
  after releasing the CVPixelBuffer: retainCount=3 useCount=0 isInUse=false
  surface 66 handed out again while the texture is alive: YES, first at frame 1
  the texture imported for frame 0 now shows seed Some(23)
== C. wgpu release order, case BindGroupKept
        6.073 ms  on_submitted_work_done callback
        6.076 ms  device.poll(Wait) returned; hook fired: false
        6.084 ms  MTLTexture dealloc hook: plane 0
```

### Do the probes measure what the report says

Read against the source, with these results:

- **"Hardware" is read back, not assumed.** `vt_helper.m:218, 262-263` copy `kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder` and `kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder` from the sessions. Sound.
- **"Same memory" is a real check.** `chain.rs:32-52` compares every byte of both planes read through the wgpu textures with the CPU-locked bytes. This is the evidence for "bit-exact"; it covers the whole plane.
- **The RGB check is narrower than "the frame".** `lib.rs:807-813` compares only pixels at least `margin` inside a complete 64x64 block. A 1080-line frame has 16 complete block rows, so **rows 1024 to 1079 are never compared**, and with margin 8 the check covers 1,105,920 of 2,073,600 pixels (53%). The report states the margin but not the missing rows. The pass threshold is 2.0 code values; the observed 0.50 is what is quoted. Because the blocks are flat, a sampling offset of up to `margin` texels would not be seen; the report says as much in Still open 4.
- **The decoded streams are all-intra, flat-block, and made by this machine's own encoder** (`vt_helper.m:203-204`: reordering off, key-frame interval 1). No B-frames, no real-world stream. The report claims nothing about order; the limit is that "real VideoToolbox output" means this synthetic stream only.
- **`cost`'s CPU column includes the per-iteration `device.poll(wait)`** that follows each timed body (`cost.rs:43-54`). In the draw rows that poll is most of the figure (call 37.8 to 84.3 microseconds, CPU 195.6 to 274.1). The report says so; the consequence is that the column is good for differences between rows, not as an absolute per-frame cost.
- **`lifetime` C hooks plane 0 only**, and no probe ran a second submission. See "Extended" for what was added.

### Citations checked

All of the following were opened at the cited lines and say what the report says:
CoreVideo (10 claims: `CVPixelBufferIOSurface.h:46-51, 56-62`; `CVPixelBuffer.h:79, 111, 155-159, 185-187, 245, 247`; `CVMetalTextureCache.h:31-34, 39-40, 84-94, 96-119, 121-128`; `CVMetalTexture.h:40-41, 80-89`),
IOSurface (6: `IOSurfaceRef.h:186-208, 236-297, 337-343, 394-403, 405-408, 410-428`),
Metal (4: `MTLDevice.h:709-717`; `MTLTexture.h:99-103, 379-389`; `MTLResource.h:84-86`),
wgpu, wgpu-core, wgpu-hal 29.0.4 and 30.0.1, wgpu-types, naga, objc2-metal (19, every bullet of section 2),
and the sibling host (9, every bullet of section 4's "Where it stands today", plus `shim.rs:69-88` and `Cargo.toml:49-51`).
Total 48, none wrong. That covers every `[V-hdr]` the Implications rely on.

One omission, found while reading `IOSurfaceRef.h` end to end. Section 1.3 says the Metal
header "states no requirement on usage, storage mode, format or size". True of `MTLDevice.h`,
but IOSurface does have a statement on the subject that the report missed:
`kIOSurfacePixelSizeCastingAllowed` - "If false the creator promises that there will be no
pixel size casting when used on the GPU. Default is true." [V-hdr] `SDK:IOSurface.framework/Headers/IOSurfaceRef.h:106-107`,
with `IOSurfaceAllowsPixelSizeCasting` at `:430-432`. It was tested here and changes nothing
(below).

### Refuted

1. **"the cache also holds a use count on a surface until it is flushed or ages out" (3.6).**
   The use count belongs to the `CVMetalTexture` object and comes back the moment that object
   is released, with no flush. What the cache keeps is a *retain* on the surface and on the
   `MTLTexture`, and on this machine it kept them through a flush and through 1.5 s (longer
   than the header's default one-second age) while the source pixel buffer was alive.
   [V-run] `extra cache`:

   ```
     pixel buffer only:                      retainCount=1 useCount=1 isInUse=true
     + 1 CVMetalTexture (plane 0):           retainCount=3 useCount=2 isInUse=true
     CVMetalTexture released, NO flush:      retainCount=3 useCount=1 isInUse=true
     asked again without a flush: same MTLTexture pointer = true; first texture's dealloc hook fired: false
     cache flushed: first texture's dealloc hook fired: false   retainCount=3 useCount=1 isInUse=true
     1.5 s later, no flush:                  retainCount=5 useCount=1 isInUse=true
     then one flush:                         retainCount=5 useCount=1 isInUse=true
     cache released:                         retainCount=1 useCount=1 isInUse=true
   ```

   (The retain count is 5 in the last lines because the loops run in between made the cache
   create a second texture for the same plane; every step ran inside its own autorelease
   pool.) The report's own listing could not tell the two apart because it released the
   `CVMetalTexture`s and flushed in one step. **Correction:** the hold is the `CVMetalTexture`,
   exactly as the header says; the cache adds no use count of its own. Two consequences the
   report does not draw: (a) a cache-made `MTLTexture` was **not deallocated** when every
   outside reference was gone, so the report's release rule ("give the use count back from the
   texture's dealloc") cannot be combined with the cache route; (b) the report's explanation
   of the 2-microsecond cache row ("the cache returned the same textures") is supported by
   the same run. Not tested: whether the cache lets go once the pixel buffer itself is released.

2. **"A guest cannot ask for either (neither has a `WGPUFeatureName`)" (section 4, item 4; carried into Implication 11).**
   True for external textures. Not true for the 16-bit formats: WebGPU gates `r16unorm` and
   `rg16unorm` behind `texture-formats-tier1` (MDN, `GPUDevice/createTexture`, "Tier 1"
   list, read 2026-11-11), the sibling host's ABI has that name
   [V-hdr] `WEBGPU:src/abi/enums.gen.rs:742`, and its conversion deliberately maps it to
   nothing: "wgpu has no equivalent for these yet" [V-hdr] `WEBGPU:src/host/convert.rs:36-42`.
   The host already converts the format itself (`C::R16Unorm => W::R16Unorm`,
   `WEBGPU:src/host/convert.rs:244, 256`). **Correction:** a guest cannot *enable* 16-bit
   formats through this host today, but a standard feature name exists. Adding
   `TEXTURE_FORMAT_16BIT_NORM` to `implicit_features()` as the report proposes would let
   every guest create `r16unorm` textures without having asked for tier 1, which is a
   conformance change to the WebGPU host, not a private detail of the import. That is a
   decision for the sibling host's owners; the import itself can instead enable the feature
   only on devices that will receive 10-bit frames. [I] for the alternatives.

### Unsupported

3. **"with or without it, creation is a validation error. [V-run]" (3.4 table).** Only "without" was run; a device with `TEXTURE_FORMAT_NV12` cannot be created on Metal, so "with" has no run behind it. The source the report cites for that path is `unreachable!()` (`wgpu-hal-29.0.4/src/metal/adapter.rs:1443-1444`), which would be a panic, not a validation error, if it were ever reached. The conclusion (no single NV12 texture on Metal) stands.
4. **"The 1080p figure agrees with the 'plane upload ~3%'" (3.6).** The two numbers measure different things: the spike's is `write_texture` of bytes already tightly packed in host memory, in a back-to-back loop; the quoted 3% is the product's staged upload at real pacing including the guest-memory path, which the report itself lists as not measured. Similar size is not agreement.
5. **"make plane textures the portable import" (Implication 3).** Every run in this report is Metal. Nothing here shows that two ordinary per-plane textures can be produced without a copy on Vulkan, DX12, Dawn or a browser, and section 4 item 9 says the browser form is `importExternalTexture`, which hands out an external texture and no plane textures. [I] for the browser fact. What the evidence supports is narrower: on Metal with wgpu 29, plane textures need no feature for 8-bit and external texture needs one.
6. **"starves the decoder's pool or makes it grow" (Implication 7).** Observed: with one surface held, the decoder allocated one more (`surface ids used = [126]`). Starvation, blocking or failure was not observed; Still open 8 admits this. The recommendation (a cap in the media host) is reasonable but rests on growth, not on starvation.
7. **"the decoder attributes of `native-media.rs` ... give buffers that import and sample the same" (3.1).** Case 3 does not use those attributes. `native-media.rs:405-409` asks for an **array** of two formats, `'420v'` and `'420f'`, and passes a decoder specification that enables hardware decode; the probe asks for the single format `'420v'` with no specification (`vt_helper.m:252-257`). The narrower statement that was run is: without `kCVPixelBufferMetalCompatibilityKey`, a `'420v'` decoder output imports and samples correctly. A `'420f'` buffer, which the real code can receive, was not run anywhere in this report.
8. **"The `MTLDevice` identity question does not arise on Apple silicon" (Still open 1).** Untagged, stated as fact, nothing run or cited. Treat as [I].

### Cost figures

Two more runs on this pass, load average 9 to 11 (the report's runs: 11 to 19). Microseconds, mean of 600:

| Row | Report, run 1 / run 2 | This pass, run 1 / run 2 |
|---|---|---|
| 1080p import (call) | 5.4 / 5.0 | 7.8 / 6.0 |
| 2160p import (call) | 4.8 / 4.8 | 6.1 / 5.0 |
| 1080p upload (call) | 441.9 / 438.1 | 433.2 / 418.2 |
| 2160p upload (call) | 1290.0 / 1231.5 | 1248.4 / 1213.3 |
| 1080p import + draw, CPU per frame | 274.1 / 195.6 | 276.7 / 211.8 |
| 1080p upload + draw, CPU per frame | 715.4 / 646.1 | 671.3 / 667.3 |
| 2160p import + draw, CPU per frame | 389.7 / 323.9 | 584.4 / 399.0 |
| 2160p upload + draw, CPU per frame | 1520.2 / 1410.2 | 1637.4 / 1591.6 |

Verbatim (this pass, run 1): `import: 2 MTLTexture + 2 wgpu texture + 2 views, then drop           7.8       6.9      10.0      68.2        7.9` and `upload: 2x queue.write_texture + submit([])                        433.2     413.1     581.0    1649.9      581.6`.

- The ordering and the scale hold: import is single-digit microseconds and flat in resolution, upload is 0.42 to 0.44 ms and 1.2 to 1.3 ms. **Confirmed.**
- "About 5 microseconds" should read **5 to 8**. "90x and 260x" becomes roughly 55x to 90x and 200x to 260x.
- "2.7% of a core at 1080p60 and 6.6% at 2160p60" are single points in a spread. Taking the difference of the two draw rows, with and without the wait, over all four runs gives **2.0% to 2.7%** and **6.1% to 8.5%**. The single figures in 3.6 and Implication 10 are over-precise, and they are loop measurements converted to a paced rate by multiplication, which Still open 10 already flags.

### Extended by this pass

All [V-run] on this machine, from `extra` in the scratch copy.

**a. The missing size/format check, on real decoder output and at absurd sizes.** The report
showed it for a hand-made buffer and a 2x texture. It also holds for a
`VTDecompressionSession` output surface, for 8192x8192 and 16384x16384 textures over a 3 MB
surface, with `MTL_DEBUG_LAYER=1`, and on surfaces created with
`kIOSurfacePixelSizeCastingAllowed = NO` (which both `CVPixelBufferCreate` and the decoder
honoured: `allowsPixelSizeCasting=false`). `MTL_SHADER_VALIDATION=1` does not catch the
oversized sample either.

```
--- layer=1 extra cast decoded nocast plane0-16384
  surface id=476 format='420v' allowsPixelSizeCasting=false planes=2 alloc=3136384
RESULT source=decoded nocast=true shape=plane0-16384: both textures created (not sampled)
--- layer=1 extra cast decoded nocast plane1-full-size
RESULT source=decoded nocast=true shape=plane1-full-size: rendered, max_err=255.00 over2=2790935 (vs pattern max_err=255.00) wgpu_errors=0
```

So the casting property is not a defence, and Implication 8 is **confirmed and strengthened**.

**b. What an oversized texture reads (Still open 7).** A 1920x1080 `RG8Unorm` texture over
the 960x540 chroma plane, read back with `copy_texture_to_buffer`:

```
(extra cast filled cast plane1-full-size: the readback follows a draw that sampled the texture)
  chroma plane: 1036800 bytes tight, bytesPerRow=1920
  hypothesis own pitch 3840: bytes mapped inside the plane=1036800 matching=63360; outside=3110400 nonzero=1124824
  hypothesis plane pitch: bytes mapped inside the plane=2071680 matching=2071680; outside=2075520 nonzero=89944
(extra oversize 5: two readbacks, nothing else)
  seed 5: alloc=3114784 plane0 offset=512 plane1 offset=2074112 => plane1 ends at 3110912 (3872 bytes before the end of the allocation)
  two readbacks identical: false (differing bytes: 0 inside the real 960x540 plane, 62656 outside it)
  bytes past the end of plane 1: 1038720 ; nonzero: 435968 ; first nonzero at +Some(34816) ; last nonzero at +Some(1038719)
  of those nonzero bytes, 435968 lie past the end of the IOSurface allocation (+3872)
```

Inside the plane's memory the texture addresses linearly with the plane's own row pitch
(every one of 2,071,680 bytes matched), so a texel with x >= 960 reads the next row. Past the
end of the plane, and past the end of the surface's allocation, the reads are **not zero and
not stable**: two consecutive readbacks of the same texture differed in 26,624 to 88,704
bytes over four runs, all of them outside the real plane, and the share of nonzero bytes past
the plane depended on what the process had done before (89,944 of 2,075,520 after a draw;
384,256 to 435,968 of 1,038,720 in the bare readback; 1,343,744 of 2,075,520 in the marker
test below; the two denominators differ because the first and third count the overlapping
half of each texture row twice). Where the bytes come from was not determined. A marker test (a wgpu texture full of `0xFE`, a
wgpu buffer full of `0x02`, a second IOSurface full of `0xFD`/`0x03`) found none of the
markers and no byte outside 16..=240, the range of the surface's own pattern:

```
  victim 0 (surface id 727): bytes past the plane=2075520 zero=731776 in 16..=240=1343744 0xFE(marker texture)=0 0x02(marker buffer)=0 0xFD(marker surface luma)=0 0x03(marker surface chroma)=0 other=0
```

That is consistent with the reads aliasing the surface's own data or the readback's own
destination, and it is **not** evidence that other resources are safe: four markers in one
process is a thin test. The design consequence is unchanged and firmer: a host bug in plane
geometry is an out-of-bounds GPU read with undefined results, so the host-side check is
mandatory, and `texture_from_raw` must never see guest-chosen dimensions.

**c. `queue.submit` alone releases a finished texture; nothing else does.** The report wrote
"(or the next `submit` runs)" from the source. Run here: after the heavy submission, all
handles dropped, no poll for 250 ms, the texture was still alive and the work-done callback
had not run; one `queue.submit` (even an empty one) released it and ran the callback.

```
== no poll, then empty submit
     3.865 ms  submit returned, every handle dropped; hook fired: false
   257.913 ms  250 ms later, device never polled; hook fired: false; work-done callback ran: false
   258.183 ms  after that submit (still no poll); hook fired: true; work-done callback ran: true
```

This **confirms** the report's release model and puts a number on the stall case in
Implication 7: a guest that goes quiet pins the surface indefinitely, not for a frame.
Source for the mechanism: `wgpu-core-29.0.4/src/device/queue.rs:1472-1477`.

**d. Storage mode Shared on decoder output.** Implication 9 pins Shared, but `chain`,
`alternatives`, `lifetime` and `cost` all leave the storage mode at its default, which reports
`MTLStorageMode(1)`, Managed, the mode the SDK deprecates; Shared had one run on a hand-made
buffer. Added here: `RESULT source=decoded nocast=false shape=ok-shared: rendered, max_err=0.50 over2=0`.
Implication 9 now has a decoder-output run behind it for NV12; P010 with Shared was not run.

### The Implications, against the evidence

| # | Assessment |
|---|---|
| 1 | **Solid** for this machine. "Bit-exact" is the plane-byte comparison; the rendered comparison is 0.50 over the interior of flat blocks and never covers rows 1024-1079. "Real VideoToolbox output" is an all-intra synthetic stream. |
| 2 | **Solid as observed**, with two limits the report leaves out: the P010 external-texture run used a hand-filled buffer, not decoder output (`alternatives.rs:225`); and it works only because wgpu-core does not check plane formats, while wgpu documents `Nv12` as `R8Unorm` + `Rg8Unorm` (`wgpu-types-29.0.4/src/texture/external_texture.rs:15-17`). A later wgpu may close that. Plane textures do not carry this risk. |
| 3 | **Overreach** in the word "portable" (Unsupported 5). The Metal finding itself is solid. |
| 4 | **Solid**; mechanism now run for both poll and submit (Extended c). Does not apply to cache-made textures (Refuted 1). |
| 5 | **Solid.** Reproduced: with the bind group kept, the callback fired and the texture was still alive. |
| 6 | **Mostly solid.** "The WebGPU host guarantees to run it" holds only while the guest keeps polling or submitting (Extended c). Device destruction and device loss with a frame imported were not run. The closure runs inside wgpu's maintenance pass on whichever thread polls; it must not call back into wgpu. [I] |
| 7 | **Half supported.** Growth by one surface was seen; starvation was not (Unsupported 6). |
| 8 | **Solid and strengthened** (Extended a, b). |
| 9 | **Solid**, now with a decoder-output run for Shared (Extended d). "Private fails Metal validation" is true only with the validation layer on; without it Private worked, as the report's table says. |
| 10 | **Solid in magnitude**; quote ranges, not points (Cost figures). "At any size" means two sizes. |
| 11 | **Partly wrong** on the feature (Refuted 2). The other three changes follow from the source read. |
| 12 | **Solid**, source read only, as the report says. |

### What a designer must not rely on

- That a texture cache's use count survives until a flush. It does not; hold the `CVMetalTexture` or take your own use count.
- That the dealloc-hook release rule works with `CVMetalTextureCache` textures. It was only shown for textures made with `newTextureWithDescriptor:iosurface:plane:`.
- That Metal, its validation layers, or `kIOSurfacePixelSizeCastingAllowed` will stop a wrong plane size or format. Nothing does.
- That reads past a plane are zeros.
- The single figures 5 microseconds, 2.7% and 6.6%.
- That plane textures are the form every backend can provide, or that adding `TEXTURE_FORMAT_16BIT_NORM` implicitly is free of consequences for the WebGPU host.
- Anything about `'420f'`, real streams with B-frames or cropping, a second thread, or another machine: none was run, here or in the original pass.
