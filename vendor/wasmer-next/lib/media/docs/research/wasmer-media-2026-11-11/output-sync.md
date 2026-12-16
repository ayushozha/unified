# wasmer-media research: output, clocks and A/V sync

Date: 2026-11-11. Scope: the output half of wasmer-media. How a decoded video
frame reaches the screen through WebGPU without copies, how audio is played,
and how the two stay in sync, on the browser host and on the native hosts.

Tags: **[V]** = read in a primary source during this research; the URL or
`path:line` follows. **[I]** = inferred or from memory, not checked.

Path abbreviations:

- `WG/` = `$SCRATCH/refs/webgpu/` (wasmer-webgpu, commit c65e1e3a, 2026-10-30)
- `GUI/` = the same directory's `refs/gui/` (wasmer-gui)
- `DAWN/` = `third_party/webgpu-dawn/third_party/dawn/src/` in this repository (Dawn 432d5a4f, 2026-10-28, the revision `WG/scripts/build-dawn.sh:16` pins)
- `DAWNH/` = `third_party/webgpu-dawn/third_party/dawn/install/include/`
- `WGPU/` = `~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/` (wgpu 29.0.4, the version `WG/Cargo.toml:52` uses)
- `SKIA/` = `third_party/WebKit/Source/ThirdParty/skia/`
- Paths without a prefix are in this repository.

## 0. Summary

1. The browser has exactly two GPU paths for a `VideoFrame`, and both exist
   today: `GPUDevice.importExternalTexture` (zero-copy, sampled as
   `texture_external`) and `GPUQueue.copyExternalImageToTexture` (one GPU
   blit into an RGBA texture). A browser never exposes a frame's Y and UV
   planes as textures.
2. Natively the zero-copy unit is a *native surface* (IOSurface, D3D11
   texture slice, dmabuf). Dawn imports all three with
   `SharedTextureMemory` and has multi-planar formats. wgpu 29 has no import
   helpers, but has `create_texture_from_hal` and, on Metal and DX12 only,
   `create_external_texture`.
3. wasmer-webgpu implements none of this yet. Both hosts refuse external
   texture bindings. The browser host has an embedder-only
   `copyExternalImage`. The handle table already has an `ExternalTexture`
   kind.
4. Skia Graphite (Nauta's renderer) does not consume external textures. It
   consumes per-plane textures (`TextureFromYUVATextures`) or an RGBA
   texture. So the contract needs three shapes: copy into a texture
   (universal), external texture (zero-copy everywhere it exists), and
   plane textures (zero-copy, native only).
5. Audio output must be a push API with a host-side ring buffer, because the
   sibling hosts never call into the guest. The clock comes from "frames
   played at host time T" queries, as in cubeb and
   `AudioContext.getOutputTimestamp`.
6. The guest should own the media clock and the frame choice. The host
   supplies three things on one monotonic clock: the audio position, the
   display's next present time and refresh interval, and frame timestamps.
   wasmer-gui lacks the present time today.
7. A host-composited video layer is the only route to DRM and the lowest
   power. It takes *encoded* samples, not frames, and needs a host-side
   synchronizer. Reserve the object model for it; do not build it first.

## 1. What exists today

### 1.1 The consumer (Nauta)

- In-tab, each frame is copied through the CPU (`copyTo` RGBA, NAPI, Skia,
  GPU upload) and about 10% of frames drop at 480p60. [V]
  `docs/plans/youtube-playback.md:16-18`
- Natively, the launcher mounts a VideoToolbox decoder as a file device at
  `/bib-media/h264`. The guest reads NV12 planes with `pread`. [V]
  `tools/wasix/browser-page/native-media.rs:1-26`
- The guest uploads planes with `wgpuQueueWriteTexture` into pooled `R8Unorm`
  and `RG8Unorm` textures, and wraps them as one Skia image. [V]
  `src/embedder/BibMediaCodec.cpp:158-209`,
  `src/graphics/GraphiteBackend.cpp:597-618`
- Colour handling today is BT.601 or BT.709, limited or full range, as an
  `SkYUVColorSpace`. [V] `src/embedder/BibMediaCodec.cpp:163-164`
- Measured at 1080p60 H.264 on an Apple M-series: 28.7% of a core with
  VideoToolbox, 21-22% with the video as a composited layer, of which the
  plane upload is about 3% and VideoToolbox about 6%. Chrome plays the same
  page at 14.6%. [V] `docs/plans/youtube-playback.md:175-184`, `:209-215`
- The plan's next step is "import the decoder's IOSurface planes as textures
  of the renderer's device", which "needs a WebGPU host import". [V]
  `docs/plans/youtube-playback.md:218-221`
- Audio is decoded and discarded. The clock is the player's own timer. [V]
  `docs/plans/youtube-playback.md:28-30`, `:47-48`
- Frames are presented by the main thread, so a long task drops them. [V]
  `docs/plans/youtube-playback.md:281-283`
- Pacing uses the display link when the embedder has one, else a 120 Hz
  timer. [V] `docs/plans/youtube-playback.md:192-197`

### 1.2 wasmer-webgpu

- "The host never calls into the guest." Callbacks are delivered as event
  records the guest polls or waits for. [V] `WG/docs/architecture.md:21`,
  `:117-143`
- External textures: "neither host provides them yet". [V]
  `WG/README.md:224-225`
- Both hosts refuse an external texture binding layout or entry with a
  validation error. [V] `WG/src/host/bind.rs:88-89`, `:171-174`;
  `WG/js/webgpu_host.js:1300-1302`, `:1319-1321`
- The handle table has an `ExternalTexture` kind that nothing creates. [V]
  `WG/src/host/table.rs:20`, `:90`; `WG/src/host/texture.rs:361-372`
- The pinned `webgpu.h` declares `WGPUExternalTexture` and says its creation
  is "extremely implementation-dependent and not defined in this header". It
  does declare `WGPUExternalTextureBindingEntry` and
  `WGPUExternalTextureBindingLayout`. [V]
  `WG/include/webgpu/webgpu.h:233-235`, `:2198-2224`
- The browser host has an embedder-side `copyExternalImage(handle, source,
  options)` that calls `GPUQueue.copyExternalImageToTexture`. It sizes a
  `VideoFrame` by `displayWidth`/`displayHeight`. It is not a guest import.
  [V] `WG/js/webgpu_host.js:171-175`, `:3168-3223`;
  `WG/docs/architecture.md:279-286`
- In a browser "GPU objects belong to the worker that created them, so each
  guest thread has its own host and handles do not cross threads". [V]
  `WG/docs/architecture.md:272-273`
- A native window surface "presents in sRGB with standard tone mapping only".
  [V] `WG/src/host/surface.rs:423-430`
- `wgpuSurfacePresent` blocks until the frame is on its way to the screen
  (vsync natively, the next animation frame in a browser). [V]
  `WG/docs/architecture.md:228-230`
- Large `write_texture` calls go through reused staging buffers (from 256 KiB,
  at most 8 buffers per device and 64 MiB per guest). The benchmark workload
  includes "NV12 1920x1080 (Y + UV planes)". [V] `WG/src/host/upload.rs:1-41`,
  `:1051`
- The Dawn host refuses guest extension structs that carry native handles,
  and refuses features outside `webgpu.h` unless the embedder opts in. [V]
  `WG/docs/dawn.md:71-74`, `:117-119`
- The surface link to wasmer-gui is a name, not a typed handle:
  `wguiWindowGetSurfaceSelector` returns a string the guest puts in
  `WGPUWasixSurfaceSourceCanvas.selector`. [V]
  `GUI/include/wasmer/gui.h:2468-2476`;
  `WG/include/webgpu/webgpu_wasix.h:25-29`

### 1.3 Nauta's browser GPU arrangement

- The renderer's `GPUDevice` lives in a shared "GPU owner" worker, not in
  the guest Worker where WebCodecs runs. [V]
  `tools/wasix/browser-page/shared-gpu-owner.js:138-146`
- The owner's `$copyExternalImage` request accepts only an `ImageBitmap`. [V]
  `tools/wasix/browser-page/shared-gpu-owner.js:142`
- The plan already says: transfer each `VideoFrame` to the shared GPU worker
  and use `copyExternalImageToTexture`. [V]
  `docs/plans/youtube-playback.md:150-155`

### 1.4 wasmer-gui timing

- `wguiWindowRequestRedraw` yields one `WindowRedrawRequested` per display
  refresh, and none while the window cannot be seen. [V]
  `GUI/include/wasmer/gui.h:2545-2551`
- Every event has a `timestamp` in nanoseconds on the clock of
  `wguiInstanceGetTime`, which hosts make "the WASI monotonic clock where
  they can". [V] `GUI/include/wasmer/gui.h:1972-1976`, `:2344-2347`
- `WGUIDisplayInfo.refreshRate` is in thousandths of a hertz, 0 if unknown.
  [V] `GUI/include/wasmer/gui.h:1646-1647`
- The redraw record carries flags (`FrameCallback`, `Exposure`) but no
  predicted presentation time. [V] `GUI/include/wasmer/gui.h:1044-1052`
  (a search of the header for present/target/deadline fields found none)
- The browser page script answers redraws from `requestAnimationFrame`. [V]
  `GUI/js/gui_page.js:714-715`
- Natively the loop counts refreshes itself. Nauta carries a patch that
  adds a `CADisplayLink` on macOS 14+. [V] `GUI/docs/architecture.md:115-121`;
  `src/patches/wasmer-gui-native-display-link.patch:1-22`

## 2. Video frame to GPU, per host

### 2.1 Browser

What the platform offers:

- `GPUExternalTexture` is "a sampleable 2D texture wrapping an external
  video frame". Its source is an `HTMLVideoElement` or a `VideoFrame`. [V]
  https://www.w3.org/TR/webgpu/ §6.4, §6.4.1
- Expiry: from an `HTMLVideoElement` it "expires (is destroyed)
  automatically in a task after it is imported". From a `VideoFrame` it
  expires "when, and only when, the source VideoFrame is closed". [V] same,
  §6.4.1
- `colorSpace` is `"srgb"` (default) or `"display-p3"`. The conversion "may
  result in values outside of the range [0, 1]". [V] same;
  https://developer.mozilla.org/en-US/docs/Web/API/GPUDevice/importExternalTexture
  (last modified 2025-10-30)
- The spec notes it "can be implemented without creating a copy" over "up to
  three 2D planes of data (e.g. RGBA, Y+UV, Y+U+V)". [V] WebGPU §6.4.1
- In WGSL an external texture is `texture_external`, read with `textureLoad`
  and `textureSampleBaseClampToEdge`. With several planes the sampler is
  applied to each plane before YUV conversion. [V] WebGPU §6.5
- Since Chrome 137 a compatible 2D `GPUTextureView` may be bound to an
  `externalTexture` binding, so one shader serves both. [V]
  https://groups.google.com/a/chromium.org/g/blink-dev/c/_uF6EV6PXRo
  (intent dated 2025-04-02); listed under Chrome 137 in
  https://developer.chrome.com/blog/new-in-webgpu-145
- `copyExternalImageToTexture` accepts `VideoFrame` among its sources. The
  destination needs `COPY_DST | RENDER_ATTACHMENT`, must be 2D and
  single-sampled, and may be `rgba8unorm`, `bgra8unorm`, `rgb10a2unorm`,
  `rgba16float`, `r8unorm`, `rg8unorm` and a few others. Destination
  `colorSpace` is `srgb` or `display-p3`. [V]
  https://developer.mozilla.org/en-US/docs/Web/API/GPUQueue/copyExternalImageToTexture
  (last modified 2026-05-21)
- Both calls are available in Web Workers. [V] the two MDN pages above
- `VideoFrame` is a transferable object and is available in dedicated
  workers. [V] https://developer.mozilla.org/en-US/docs/Web/API/VideoFrame
  (last modified 2026-11-10)
- Output frames hold decoder resources: authors are "encouraged to call
  close() on output VideoFrames immediately", and failing to "can cause
  decoding to stall". [V] https://www.w3.org/TR/webcodecs/ (Working Draft,
  2026-11-09)
- Chrome added `VideoFrame` as a source for both calls in Chrome 116, and
  describes external texture sampling as "potentially in a 0-copy way". [V]
  https://developer.chrome.com/blog/new-in-webgpu-116

Support for `importExternalTexture` with a `VideoFrame` source, as listed on
2026-11-11: Chrome and Edge 144+ full, 116-143 partial; Safari 26.0+;
Firefox 144+ on desktop; Firefox for Android not supported. [V]
https://caniuse.com/mdn-api_gpudevice_importexternaltexture_videoframe_source
Firefox's support is reported to have started on Windows only, with Linux
still blocked. [I] (search result quoting Bugzilla 1983594 and 2026570; the
bugs were not opened)

Paths, best first:

| Path | Copies | Guest sees | Notes |
|---|---|---|---|
| `importExternalTexture({source: frame})` | 0 [V spec note] | `texture_external`, RGB in `srgb` or `display-p3` | Valid until `frame.close()` [V] |
| `copyExternalImageToTexture` | 1 GPU blit, 0 CPU [I] | An RGBA texture it created | Works with any renderer. Exists host-side today [V 1.2] |
| `frame.copyTo()` into Wasm memory, then `writeTexture` | 2+ CPU copies | Planes or RGBA | Today's path: 10% drops at 480p60 [V 1.1] |

Constraints when the `GPUDevice` is in another worker than the decoder:

- The frame must be transferred (`postMessage(frame, [frame])`) to the
  worker that owns the device, since GPU objects do not cross workers. [V
  1.2, VideoFrame transferable]
- After a transfer the sender's object is detached, and the receiver must
  call `close()`. [I]
- The external texture dies with the frame, so the owner worker has to keep
  the frame open until the command buffer that samples it is submitted. [I]
  (the spec only says expiry happens at close)
- The alternative is to run the WebCodecs decoder in the worker that owns
  the device. Only compressed chunks then cross workers. [I]
- Synchronisation is the browser's: no fence is exposed. [I]

There is no way to get a frame's Y and UV planes as `GPUTexture`s. The only
sources are the two calls above. Copying into `r8unorm` or `rg8unorm`
destinations converts to RGB first; it does not extract planes. [I]

emdawnwebgpu precedent: since Chrome 145 (2026-01-28), "wgpu::ExternalTexture
support has been added to Emdawnwebgpu", and it "can only be imported from
JavaScript code". [V] https://developer.chrome.com/blog/new-in-webgpu-145
The mechanism is `WebGPU.importJsExternalTexture(obj)`, which registers a JS
`GPUExternalTexture` under a C handle; bind group creation then reads
`WGPUExternalTextureBindingEntry`. [V]
`DAWN/third_party/emdawnwebgpu/pkg/webgpu/src/library_webgpu.js:86-94`,
`:187`, `:1460-1463`, `:1590-1591`

### 2.2 macOS (VideoToolbox, IOSurface)

- A Metal texture can be created over one plane of an IOSurface:
  `MTLDevice.makeTexture(descriptor:iosurface:plane:)`, macOS 10.11+. [V]
  https://developer.apple.com/documentation/metal/mtldevice/maketexture(descriptor:iosurface:plane:)
- `kCVPixelBufferMetalCompatibilityKey` marks a pixel buffer as usable with
  Metal. [V]
  https://developer.apple.com/documentation/corevideo/kcvpixelbuffermetalcompatibilitykey
- VideoToolbox output buffers are IOSurface-backed when the session's
  destination attributes ask for it, in `420v`/`420f` (NV12) for 8-bit and
  `x420` (P010) for 10-bit. [I]

On Dawn:

- `SharedTextureMemoryIOSurfaceDescriptor { ioSurface, allowStorageBinding }`
  chained on `SharedTextureMemoryDescriptor`, then
  `device.ImportSharedTextureMemory`, `memory.GetProperties`,
  `memory.CreateTexture`. [V] `DAWN/src/dawn/dawn.json:2209`, `:2036`,
  `:2084`; `DAWNH/dawn/webgpu.h:4898`, `:5051-5052`
- The texture is usable on the queue only between `BeginAccess` and
  `EndAccess`. `BeginAccess` takes `{concurrentRead, initialized, fences}`.
  `EndAccess` returns the fences of the texture's last use. "Only one
  texture may have access to the memory at a time." [V]
  `DAWN/docs/dawn/features/shared_texture_memory.md`;
  `DAWN/src/dawn/dawn.json:2230`, `:2243`
- On Metal the end state can carry a `commandsScheduledFuture`, and fences
  are `MTLSharedEvent`s. [V] `DAWN/src/dawn/dawn.json:2255`, `:2366`
- Imported NV12 has format `R8BG8Biplanar420Unorm`: plane 0 `R8Unorm` at full
  size, plane 1 `RG8Unorm` at quarter size. P010 is
  `R10X6BG10X6Biplanar420Unorm` with `R16Unorm` and `RG16Unorm` planes.
  Planes are selected with `TextureAspect::Plane0Only` and `Plane1Only`.
  Multi-planar textures support `TextureBinding` and `CopySrc` and "cannot be
  created directly, only imported". [V]
  `DAWN/docs/dawn/features/multi_planar_formats.md`
- The Metal backend enables `DawnMultiPlanarFormats`, `MultiPlanarFormatP010`,
  `MultiPlanarRenderTargets`, `SharedTextureMemoryIOSurface`,
  `SharedFenceMTLSharedEvent` and `Unorm16FormatsForExternalTexture`. [V]
  `DAWN/src/dawn/native/metal/PhysicalDeviceMTL.mm:708-719`, `:782-788`
- An external texture is made from the plane views:
  `wgpuDeviceCreateExternalTexture(device, &desc)` with
  `WGPUExternalTextureDescriptor { plane0, plane1, cropOrigin, cropSize,
  apparentSize, doYuvToRgbConversionOnly, yuvToRgbConversionMatrix[12],
  srcTransferFunctionParameters[7], dstTransferFunctionParameters[7],
  gamutConversionMatrix[9], mirrored, rotation }`. The object has `Destroy`,
  `Expire` and `Refresh`. [V] `DAWNH/dawn/webgpu.h:3596-3611`, `:4876`,
  `:4910-4912`; `DAWN/src/dawn/dawn.json:1849` (array lengths 12, 7, 7, 9)
- This is the path Dawn's own macOS video test takes. [V]
  `DAWN/src/dawn/tests/end2end/VideoViewsTests_mac.cpp:111-127`

On wgpu 29.0.4:

- `Device::create_texture_from_hal::<A>(hal_texture, &desc)` wraps a backend
  texture. Metal's is built with `metal::Device::texture_from_raw(raw
  MTLTexture, format, raw_type, array_layers, mip_levels, copy_size)`. [V]
  `WGPU/wgpu-29.0.4/src/api/device.rs:325-343`;
  `WGPU/wgpu-hal-29.0.4/src/metal/device.rs:358-374`
- wgpu-hal has no IOSurface code. [V] (a recursive search of
  `WGPU/wgpu-hal-29.0.4/src` for "iosurface" found no file) The host creates
  the two `MTLTexture`s itself with the Apple call above. [I]
- `TextureFormat::NV12` and `P010` are DX12 and Vulkan only. [V]
  `WGPU/wgpu-types-29.0.4/src/features.rs:1000-1021` So on Metal the import
  is two single-plane textures (`R8Unorm`, `Rg8Unorm`), not one multi-planar
  texture. [I]
- `Device::create_external_texture(&desc, planes)` exists.
  `Features::EXTERNAL_TEXTURE` is supported on DX12 and Metal only. Formats:
  `Rgba`, `Nv12` (R8 + RG8), `Yu12` (three R8). The descriptor has
  `yuv_conversion_matrix: [f32; 16]`, `gamut_conversion_matrix: [f32; 9]`,
  and source and destination transfer functions `{a, b, g, k}`. [V]
  `WGPU/wgpu-29.0.4/src/api/device.rs:346-358`;
  `WGPU/wgpu-types-29.0.4/src/features.rs:1023-1038`;
  `WGPU/wgpu-types-29.0.4/src/texture/external_texture.rs:10-18`, `:68-106`;
  `WGPU/wgpu-hal-29.0.4/src/metal/adapter.rs:1050`,
  `WGPU/wgpu-hal-29.0.4/src/dx12/adapter.rs:484`
- External textures first shipped in wgpu v27.0.0 (released 1 October,
  presumably 2025), "currently only supported on DX12". [V]
  https://github.com/gfx-rs/wgpu/releases/tag/v27.0.0
- wgpu's external texture format list has no 10-bit entry. [V]
  `external_texture.rs:10-18`

Copies, sync, lifetime:

- Copies: 0. [I]
- Sync: a frame is complete when VideoToolbox's output callback delivers it.
  There is no decode fence to wait on. [I]
- Lifetime: the media host must keep the `CVPixelBuffer` retained (and the
  IOSurface in use) until the GPU has finished the last command buffer that
  sampled it. With Dawn that moment is the `EndAccess` fence or
  `commandsScheduledFuture`. With wgpu it is `on_submitted_work_done` after
  the last submit that used the texture. [I]
- Pool: VideoToolbox's buffer pool grows on demand, so held frames cost
  memory rather than stalling the decoder. Cap the number of frames a guest
  may hold. [I]

### 2.3 Windows (Media Foundation, D3D11)

- A decoder MFT receives the D3D11 device through `IMFDXGIDeviceManager`
  (`MFT_MESSAGE_SET_D3D_MANAGER`). It allocates one 2D texture *array* with
  `D3D11_BIND_DECODER` plus the flags in `MF_SA_D3D11_BINDFLAGS`, and wraps
  each slice with `MFCreateDXGISurfaceBuffer`. [V]
  https://learn.microsoft.com/en-us/windows/win32/medfound/supporting-direct3d-11-video-decoding-in-media-foundation
  (updated 2025-03-11)
- The array size is fixed at allocation (reference frames, three for
  deinterlacing, buffering). The decoder tracks which samples the renderer
  still holds through `IMFTrackedSample`. [V] same page
- So frames a client holds are taken from the decoder's fixed pool, and
  holding too many stalls decoding. [I]
- The client reads the texture and slice index with
  `IMFDXGIBuffer::GetResource` and `GetSubresourceIndex`. [I]
- `DXGI_FORMAT_NV12`: luminance views are `R8_UNORM`, chrominance views
  `R8G8_UNORM` at half width and height; width and height must be even.
  `DXGI_FORMAT_P010`: `R16_UNORM` and `R16G16_UNORM`, with the low 6 bits not
  enforced. [V]
  https://learn.microsoft.com/en-us/windows/win32/api/dxgiformat/ne-dxgiformat-dxgi_format
- Sharing a D3D11 texture with another device needs
  `D3D11_RESOURCE_MISC_SHARED_NTHANDLE | D3D11_RESOURCE_MISC_SHARED`, and for
  NV12 "at-least D3D11_SHARED_RESOURCE_TIER_2". [V]
  `DAWN/src/dawn/tests/end2end/VideoViewsTests_win.cpp:86-93`, `:154`
- Dawn D3D12 enables `SharedTextureMemoryDXGISharedHandle`,
  `SharedTextureMemoryD3D12Resource`, `SharedFenceDXGISharedHandle` and
  `DawnMultiPlanarFormats`. Dawn D3D11 additionally enables
  `SharedTextureMemoryD3D11Texture2D` and `MultiPlanarFormatP010`. [V]
  `DAWN/src/dawn/native/d3d12/PhysicalDeviceD3D12.cpp:155-168`, `:245-247`;
  `DAWN/src/dawn/native/d3d11/PhysicalDeviceD3D11.cpp:176-188`
- `SharedTextureMemoryDXGISharedHandleDescriptor { handle, useKeyedMutex }`.
  [V] `DAWN/src/dawn/dawn.json:2198`
- wgpu: `dx12::Device::texture_from_raw(ID3D12Resource, format, dimension,
  size, mip_level_count, sample_count)`; NV12 on DX12, P010 when the adapter
  supports it; external textures on DX12. On Vulkan under Windows there is
  `texture_from_d3d11_shared_handle`. [V]
  `WGPU/wgpu-hal-29.0.4/src/dx12/device.rs:448-468`;
  `WGPU/wgpu-hal-29.0.4/src/dx12/adapter.rs:480-484`, `:562`;
  `WGPU/wgpu-hal-29.0.4/src/vulkan/device.rs:544-548`

Best achievable path: [I] for the whole paragraph. Decoder slices are not
normally created shareable, and a slice of an array cannot be opened alone on
D3D12. The common design is one GPU copy on the D3D11 device from the decoder
slice into a small pool of standalone shareable NV12 textures, opened once on
the D3D12 device (`ID3D12Device::OpenSharedHandle`) and synchronised with a
shared fence (`ID3D11Fence`/`ID3D12Fence`) or a keyed mutex. That is zero CPU
copies and one GPU copy, and it also returns the decoder's slice at once,
which removes the pool-exhaustion risk. Whether `MF_SA_D3D11_SHARED` /
`MF_SA_D3D11_SHARED_WITHOUT_MUTEX` make the decoder's own array openable on
D3D12 was not verified.

### 2.4 Linux (VA-API, dmabuf, Vulkan)

- `vaExportSurfaceHandle` exports a surface with flags
  `VA_EXPORT_SURFACE_READ_ONLY`/`WRITE_ONLY`/`READ_WRITE` and
  `SEPARATE_LAYERS` (NV12 as separate luma and chroma) or `COMPOSED_LAYERS`.
  "This does not perform any synchronisation": call `vaSyncSurface` before an
  external reader uses it. The caller owns the exported handles and must
  close them. [V] https://raw.githubusercontent.com/intel/libva/master/va/va.h
- The DRM PRIME 2 descriptor carries, per object, an fd, size and format
  modifier, and per layer a DRM format with plane offsets and pitches. [I]
  (the struct's page returned 404)
- Dawn: `SharedTextureMemoryDmaBufDescriptor { size, drmFormat, drmModifier,
  planeCount, planes[{fd, offset, stride}] }`. The Vulkan backend enables
  `SharedTextureMemoryDmaBuf`, `SharedFenceSyncFD` and
  `DawnMultiPlanarFormats`. [V] `DAWN/src/dawn/dawn.json:2153-2162`;
  `DAWN/src/dawn/native/vulkan/PhysicalDeviceVk.cpp:496`, `:595`, `:658`
- `MultiPlanarFormatP010` was not among the features the Vulkan backend
  enables in the lines searched. [V] (absence in the search output)
- wgpu: `vulkan::Device::texture_from_raw(vk_image, desc, drop_callback,
  memory)` wraps a `VkImage` the caller created; wgpu-hal has no dmabuf
  import helper; `EXTERNAL_TEXTURE` is not supported on Vulkan; NV12 and P010
  formats are. [V] `WGPU/wgpu-hal-29.0.4/src/vulkan/device.rs:398-411`;
  `WGPU/wgpu-types-29.0.4/src/features.rs:1000-1038`
- So on wgpu/Vulkan the host must import the dmabuf itself
  (`VK_EXT_external_memory_dma_buf`, `VK_EXT_image_drm_format_modifier`) and
  can offer plane views of an NV12 texture, but not an external texture. [I]
- VA surface pools are fixed when the decode context is created, so held
  frames can starve the decoder, as on Windows. [I]

### 2.5 CPU planes (every host's fallback)

- Software decoders, and hardware decoders without an import path, give
  I420 or NV12 in memory.
- Today those bytes go host to guest memory (`pread`), then guest to host
  (`wgpuQueueWriteTexture`), then into a staging buffer. [V]
  `tools/wasix/browser-page/native-media.rs:21-26`; `WG/src/host/upload.rs:1-10`
- If the media host owns the frame, it can write the planes into textures
  directly and skip the round trip through guest memory. [I]
- Measured cost of plane upload today: about 3% of a core at 1080p60. [V]
  `docs/plans/youtube-playback.md:212-213`

### 2.6 Formats and colour, across hosts

| Host path | What a shader samples | 10-bit |
|---|---|---|
| Browser external texture | RGB after conversion to `srgb` or `display-p3`, possibly outside [0,1] [V §2.1] | Handled by the browser [I] |
| Browser copy | RGBA in the destination format, `rgba16float` allowed [V §2.1] | Yes, into `rgba16float` or `rgb10a2unorm` [I] |
| Dawn planes | `R8`+`RG8`, or `R16`+`RG16` with 10 significant high bits [V §2.2] | Metal, D3D11 [V]; D3D12 and Vulkan not confirmed |
| Dawn external texture | RGB, via the descriptor's matrix, transfer functions and gamut matrix [V §2.2] | With `Unorm16FormatsForExternalTexture` [V `DAWN/docs/dawn/features/unorm16_formats_for_external_texture.md`] |
| wgpu planes | `R8`+`RG8` (two textures on Metal; NV12 views on DX12, Vulkan) [V/I §2.2-2.4] | DX12, Vulkan only [V] |
| wgpu external texture | RGB, `Rgba`/`Nv12`/`Yu12` only [V] | No [V] |

- A frame therefore needs colour metadata of its own, independent of the
  path: primaries, transfer, matrix, full or limited range (the members of
  WebCodecs `VideoColorSpace`), plus visible rectangle, display size,
  rotation and flip. [V] members listed at
  https://developer.mozilla.org/en-US/docs/Web/API/VideoFrame
- The exact `VideoPixelFormat` list (including the 10- and 12-bit planar
  formats) was not read from the spec. [I]

HDR output:

- Browser: canvas `format: "rgba16float"` with `toneMapping: { mode:
  "extended" }` (Chrome 129). `standard` clamps to SDR; `extended` allows the
  display's HDR range. Canvas `colorSpace` is `srgb` or `display-p3` only.
  [V] https://developer.mozilla.org/en-US/docs/Web/API/GPUCanvasContext/configure
  (last modified 2026-10-12); https://developer.chrome.com/blog/new-in-webgpu-129
- No `rec2100-pq` or `rec2100-hlg` canvas colour space was found as shipped.
  [I] (one search; an undated explainer proposes them)
- macOS: `CAMetalLayer.wantsExtendedDynamicRangeContent` stops clamping at
  1.0 and clamps at the screen's maximum EDR value instead; `edrMetadata`
  describes tone mapping. [V]
  https://developer.apple.com/documentation/quartzcore/cametallayer/wantsextendeddynamicrangecontent
  The layer then needs a float or 10-bit pixel format and an extended or
  PQ/HLG colour space. [I]
- Windows: flip-model swap chain, either `R16G16B16A16_FLOAT` in scRGB
  (`DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709`, 1.0 = 80 nits on an HDR
  display) or `R10G10B10A2_UNORM` with
  `IDXGISwapChain3::SetColorSpace1(DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020)`.
  SDR content composited by the app must be scaled to the user's SDR white
  level. [V]
  https://learn.microsoft.com/en-us/windows/win32/direct3darticles/high-dynamic-range
  (updated 2025-09-19)
- wasmer-webgpu windows are sRGB with standard tone mapping today (§1.2), so
  HDR output is blocked on the WebGPU host, not on the media API.

## 3. The contract between wasmer-media and wasmer-webgpu

### 3.1 What the renderer can consume

- Skia Graphite has no external texture support: a search of
  `SKIA/src/gpu/graphite` for `ExternalTexture` and `texture_external` found
  nothing. [V]
- It takes YUV as per-plane backend textures:
  `SkImages::TextureFromYUVATextures(recorder, YUVABackendTextures,
  colorSpace, releaseProc, ctx)`. [V] `SKIA/include/gpu/graphite/Image.h:276-282`
- A plane of a multi-planar Dawn texture is expressible:
  `BackendTextures::MakeDawn(planeDimensions, DawnTextureInfo, WGPUTexture)`
  with `DawnTextureInfo::fAspect`. [V]
  `SKIA/include/gpu/graphite/dawn/DawnGraphiteTypes.h:32`, `:131-141`
- The release proc runs after Skia's last GPU use, which is how Nauta
  returns plane sets to its pool today. [V]
  `src/graphics/GraphiteBackend.cpp:609-617`

So for Graphite: natively, plane textures are the zero-copy input; in a
browser, only an RGBA texture filled by a GPU copy is possible, or a blit
pass of the guest's own that samples `texture_external`. [I]

### 3.2 The three candidate contracts

**(A) Import as an external texture.**

- Browser: `device.importExternalTexture({ source: frame, colorSpace })`,
  registered in the WebGPU host's table under the existing `ExternalTexture`
  kind. Implementable today where §2.1's support table says so.
- Dawn host: `wgpuDeviceCreateExternalTexture` over imported plane views.
  Implementable today on Metal, D3D and Vulkan (§2.2-2.4).
- wgpu host: `create_external_texture` on Metal and DX12; not on Vulkan
  (§2.2).
- Guest side: WGSL `texture_external`. Not consumable by Graphite (§3.1).
- Verdict: the right zero-copy shape for guests that write their own
  shaders, and for a guest-side blit. Not universal.

**(B) Copy into a texture the guest owns.**

- Browser: `copyExternalImageToTexture`. The host function exists (§1.2);
  it needs to become a guest import.
- Native: the host runs one render pass that samples the imported planes
  and writes RGB, or a `write_texture` for CPU frames. Needs a small
  host-owned pipeline per device. [I]
- Guest side: an ordinary `WGPUTexture`. Works with every renderer.
- Verdict: implementable on both hosts today. It is the only shape that is.
  Costs one GPU blit and RGBA memory per shown frame.

**(C) Hand the guest a shared-texture-memory handle.**

- A guest cannot hold an `IOSurfaceRef`, a `HANDLE` or an fd, and the
  WebGPU host already refuses native handles from guests (§1.2).
- Browsers have no equivalent.
- Verdict: not a guest ABI. It is the native hosts' internal mechanism for
  (A), (B) and plane import.

**(A') Import as plane textures (native only).**

- Returns up to three `WGPUTexture` handles (or one multi-planar texture
  with plane aspects on Dawn) plus layout, matrix and range.
- Zero-copy for Graphite and any renderer with its own YUV shader.
- Not implementable in a browser (§2.1). Must be a queryable capability.

### 3.3 Recommended shape

Put the functions in the WebGPU extension header and have them name the
frame by a neutral token, the way a surface names a window:

- Precedent: wasmer-gui gives a selector string and
  `WGPUWasixSurfaceSourceCanvas` consumes it; neither header includes the
  other. [V §1.2]
- It mirrors the web, where both calls are methods of `GPUDevice` and
  `GPUQueue` taking a source. [V §2.1]
- wasmer-webgpu stays usable without wasmer-media (an embedder's own image,
  a capture, a camera frame can mint tokens too). [I]

Sketch (names illustrative):

```c
// wasmer-media
uint64_t wmediaVideoFrameGetExternalImage(WMediaVideoFrame frame); // token, valid until the frame is closed

// webgpu_wasix.h
typedef struct WGPUWasixExternalImage { uint64_t token; } WGPUWasixExternalImage;

WGPUStatus wgpuWasixQueueCopyExternalImageToTexture(      // (B) always available
    WGPUQueue, const WGPUWasixCopyExternalImageSourceInfo* /* image, origin, flipY */,
    const WGPUWasixCopyExternalImageDestInfo* /* texture, mipLevel, origin, colorSpace, premultipliedAlpha */,
    const WGPUExtent3D* copySize);

WGPUExternalTexture wgpuWasixDeviceImportExternalTexture( // (A) feature-gated
    WGPUDevice, const WGPUWasixExternalTextureDescriptor* /* image, colorSpace */);

WGPUStatus wgpuWasixDeviceImportExternalImagePlanes(      // (A') feature-gated, native only
    WGPUDevice, WGPUWasixExternalImage, WGPUWasixImportedPlanes* /* out: textures[3], count,
    format, yuvToRgb[12], range, crop */);
```

What must be added to wasmer-webgpu:

1. A registry of external images shared by the hosts of one guest process:
   token to `VideoFrame` in JS, token to a native surface (IOSurface, D3D11
   texture and slice, dmabuf planes, or CPU planes) in Rust. Both hosts
   already find per-process state through the guest's memory. [V]
   `WG/docs/architecture.md:244-245`
2. Lift the refusal of `ExternalTextureBindingLayout` and
   `ExternalTextureBindingEntry` in both hosts, and create entries of the
   `ExternalTexture` kind (§1.2).
3. Three imports in `spec/abi.json` plus feature names a guest can query,
   and a minor ABI bump. A guest that uses an addition imports it, so an old
   host fails at instantiation, not later. [V] `WG/docs/architecture.md:303-307`
4. wgpu host: request `Features::EXTERNAL_TEXTURE` where the adapter has it;
   build plane textures with `create_texture_from_hal`.
5. Dawn host: enable `SharedTextureMemory*`, `SharedFence*` and the
   multi-planar features internally on the guest's device. Guests still
   cannot name them (§1.2).
6. Lifetime: the WebGPU host holds a reference on the external image for as
   long as an imported texture or external texture lives, and until the GPU
   has finished the last submission that used it (§2.2). The media host
   returns the surface to the decoder only after that.
7. Browser threading: the import must run in the worker that owns the
   device. Either the media JS host decodes in that worker, or it transfers
   the frame there before the token is used (§2.1).

Expiry rule to copy from the web: an imported external texture is valid
until the frame is closed, and closing the frame is the guest's job. [V §2.1]

## 4. Host-composited video layer

What it is: the host owns a native video layer or a real `<video>` element,
positioned under or over the guest's surface, and presents frames itself.

Why it exists:

- DRM. Protected content is decoded and composited by the system; the app
  never sees pixels. On Apple, `AVSampleBufferDisplayLayer` "displays
  compressed or uncompressed video frames" and has `preventsCapture` and
  `isOutputObscuredDueToInsufficientExternalProtection`. [V]
  https://developer.apple.com/documentation/avfoundation/avsamplebufferdisplaylayer
- On Windows, the Media Engine can render to a windowless swap chain whose
  handle (`IMFMediaEngineEx::GetVideoSwapchainHandle`) is given to the
  compositor. [V]
  https://learn.microsoft.com/en-us/windows/win32/api/mfmediaengine/nf-mfmediaengine-imfmediaengineex-getvideoswapchainhandle
- Power: the system compositor can scan the decoder's surface out directly
  (an overlay plane), skipping the app's GPU pass. [I]
- Smoothness independent of the guest's main thread, which is Nauta's
  remaining source of drops (§1.1).

How it would attach to wasmer-gui:

- A layer belongs to a `WGUIWindow` and has a rectangle in the window's
  physical pixels, a z-order (below or above the WebGPU surface), a clip
  rectangle and visibility. [I]
- Below the surface is the general case ("hole punching"): the guest clears
  the video rectangle to transparent, and the surface must be configured
  with premultiplied alpha. [I]
- Natively: a `CALayer` sibling of the `CAMetalLayer`; a DirectComposition
  visual; a Wayland subsurface. [I]
- Browser: a `<video>` element under the canvas, created by the page script.
  It is fed by Media Source Extensions for encoded data, or by a
  `VideoTrackGenerator` for decoded frames. [I]
- `VideoTrackGenerator` is exposed only in dedicated workers and has a
  `writable` stream of `VideoFrame`s; there is no working-group consensus on
  audio. The older `MediaStreamTrackGenerator` is a previous proposal. [V]
  https://www.w3.org/TR/mediacapture-transform/ (Working Draft, 2026-04-16)

What the guest loses:

- Arbitrary transforms, filters, blend modes, masks and non-rectangular
  clips on the video. [I]
- Readback: drawing the video into a canvas or a texture. [I]
- Interleaving: content can be entirely above or entirely below the video,
  not between two videos' layers without more layers. [I]
- Frame-exact positioning: the layer moves in the system compositor, the
  page in the guest's frame, so scrolling can lag by a frame. [I]
- Frame choice: the host presents, so the host must own timing (§6.4).

Design consequence: for DRM the layer path must take *encoded* samples,
because decoding happens inside the protected pipeline. That makes it a
different sink at the top of the API (a renderer fed with chunks, bound to a
window rectangle), not a variant of "show this decoded frame". Reserve the
object and the capability bit; do not let the frame-based API assume frames
are always readable. [I]

## 5. Audio output

### 5.1 What the platforms give

Web Audio:

- `AudioContext` and `BaseAudioContext` are `[Exposed=Window]`. A guest in a
  Worker cannot create one. [V] https://webaudio.github.io/web-audio-api/
- `baseLatency` is the processing latency between the destination node and
  the audio subsystem; `outputLatency` is "the estimation in seconds of
  audio output latency", and can change while running. [V] same
- `getOutputTimestamp()` returns `contextTime` (the stream position the
  device is rendering, on the `currentTime` timeline) and `performanceTime`
  (when that sample was rendered, on the `performance.now()` timeline). [V]
  https://developer.mozilla.org/en-US/docs/Web/API/AudioContext/getOutputTimestamp
  (Baseline since April 2021)
- `latencyHint` is `"interactive"` (default), `"balanced"` or `"playback"`.
  If the requested `sampleRate` differs from the device's, the user agent
  resamples. [V] Web Audio spec
- The default render quantum is 128 frames. A `"hardware"` render size hint
  exists. [V] same
- `sinkId` selects the output device; sink type `"none"` processes the graph
  without playing it; `sinkchange` fires after `setSinkId()`. [V] same
- States: `"suspended"`, `"running"`, `"closed"`, `"interrupted"`. A user
  agent may allow `suspended` to `running` only with sticky activation. [V]
  same
- Chrome: since Chrome 71 a context created before a user gesture starts
  `suspended` and needs `resume()` after one. Muted autoplay is always
  allowed. Cross-origin iframes need `allow="autoplay"`. [V]
  https://developer.chrome.com/blog/autoplay
- `AudioContext.playbackStats` reports underrun counts and durations,
  refreshed about once a second; MDN still labels it experimental. [I]
  (search summary; the pages were not opened)
- The documented pattern for Wasm audio is a Worker plus two
  `SharedArrayBuffer`s (state and samples) with `Atomics`: the worklet's
  `process()` reads 128 frames per call, must never block, and on underflow
  outputs a glitch. [V]
  https://developer.chrome.com/blog/audio-worklet-design-pattern
- Hidden pages: Chrome throttles timers to once a second, or once a minute
  after 5 minutes, unless the page made sound in the last 30 seconds.
  `requestAnimationFrame` does not run while hidden. [V]
  https://developer.chrome.com/blog/timer-throttling-in-chrome-88

Native libraries:

- cubeb: pull callback `long cb(stream, user, input, output, nframes)`;
  returning fewer frames drains the stream. `cubeb_stream_get_position`
  (frames), `cubeb_stream_get_latency` (frames, may be unsupported),
  `cubeb_get_preferred_sample_rate`, `cubeb_get_min_latency`,
  `cubeb_get_max_channel_count`, `cubeb_stream_set_volume` (0.0-1.0),
  `cubeb_stream_register_device_changed_callback`,
  `cubeb_enumerate_devices`, `cubeb_register_device_collection_changed`.
  Formats: S16 and float32. Rate 1000-384000 Hz, 1-8 channels, layouts as
  SMPTE-ordered channel masks (mono, stereo, quad, 3F2-LFE and so on).
  States: started, stopped, drained, error. [V]
  https://raw.githubusercontent.com/mozilla/cubeb/master/include/cubeb/cubeb.h
- cpal 0.18.2: pull callback receiving `&mut [T]` and an
  `OutputCallbackInfo`. `OutputStreamTimestamp { callback, playback }`:
  `playback` is "the predicted instant that data written will be delivered
  to the device". Its overview mentions no hot-plug notification, resampler
  or mixer. [V] https://docs.rs/cpal/latest/cpal/ ,
  https://docs.rs/cpal/latest/cpal/struct.OutputStreamTimestamp.html
- Apple's high-level equivalent: `AVSampleBufferAudioRenderer` (volume,
  `isMuted`, `audioOutputDeviceUniqueID`, `audioTimePitchAlgorithm`,
  `allowedAudioSpatializationFormats`), which must be added to an
  `AVSampleBufferRenderSynchronizer`. [V]
  https://developer.apple.com/documentation/avfoundation/avsamplebufferaudiorenderer

### 5.2 Design choices

**Push, not pull.** A pull callback is a host-to-guest call, which the
sibling hosts rule out (§1.2). The guest writes into a host-side ring buffer
and is told when there is room. [I]

- `write(stream, frames, count)` returns the number of frames accepted and
  never blocks. A full buffer is back-pressure, not an error.
- "Room available" and state changes arrive as event records through the
  same poll/wait scheme the WebGPU shim uses (§1.2), so one wait covers GPU,
  window and audio events. [I]
- Ring capacity is requested by the guest in frames and clamped by the host;
  about 200-500 ms suits media playback, less for games. [I]

**Format.** Interleaved 32-bit float is the only format every backend takes
natively (Web Audio is float-only; cubeb and cpal take float32). [V §5.1 for
cubeb, cpal] [I for the rest]

- The guest asks for a sample rate and channel count. The stream reports the
  rate it actually runs at.
- Default: the host accepts the guest's rate and resamples if the device
  differs. In a browser that is `new AudioContext({ sampleRate })`, which
  the spec says is resampled to the device. [V §5.1]
- Offer `preferredSampleRate` so a guest with its own resampler can avoid a
  second one. [I]
- Also accept S16 on write as a convenience, converted on the host. [I]

**Position and latency.** One query returns a consistent snapshot:

```c
typedef struct WMediaAudioPosition {
    uint64_t framesWritten;   // accepted by the ring so far
    uint64_t framesPlayed;    // have reached the device (heard, per the host's best estimate)
    uint64_t hostTime;        // ns, monotonic clock, at which framesPlayed was true
    uint64_t outputLatency;   // ns, device + OS + host buffering after the ring
    uint64_t underrunFrames;  // silence inserted because the ring was empty
    uint32_t underrunCount;
    uint32_t state;           // Running, Suspended, Blocked, Interrupted, Closed
} WMediaAudioPosition;
```

- This is `cubeb_stream_get_position` plus latency, and
  `getOutputTimestamp()` in one call. [V §5.1 for both originals]
- `framesPlayed` and `hostTime` as a pair let the guest extrapolate between
  queries without assuming callbacks are regular. [I]
- Underruns are counted, not signalled per event; an optional event marks
  the first one after a refill. [I]

**Autoplay.** A stream created without user activation starts in a distinct
`Blocked` state, and a state-change event reports when it runs. [I]

- While blocked, `framesPlayed` does not advance. The guest then either
  holds playback (what a page sees when `play()` is refused) or plays muted
  on the wall clock, which browsers always allow. [V §5.1 for the policy]
- The host retries `resume()` from a real input event in the page. The
  wasmer-gui page script already listens for `pointerdown` on the canvas.
  [V] `GUI/js/gui_page.js:1228`
- `Interrupted` (a call, another app taking the device) maps to the spec
  state of the same name. [V §5.1]

**Devices.** Version 1: the default output only, plus an event when the
device (and so rate or latency) changed; the host re-routes and the stream
keeps its handle. Later: enumerate opaque ids with labels and select one
(`setSinkId` in a browser, `output_device` in cubeb). Labels are
privacy-gated in browsers. [I]

**Volume and mute** per stream (a `GainNode`; `cubeb_stream_set_volume`).
[V for cubeb] [I]

**Several streams.** A guest may open several; the host mixes. In a browser
that is one `AudioContext` with one worklet node per stream. Natively it is
one device stream with a host mixer, or one OS stream each. [I]

**Channel layouts.** Mono and stereo first. Reserve a channel-mask field in
SMPTE order (as cubeb uses [V]) for 5.1 and 7.1. Spatial audio stays out of
scope; a bit-exact pass-through mode can be added later. [I]

### 5.3 Browser host specifics

- The page creates the `AudioContext` and an `AudioWorkletNode`; the guest's
  Worker cannot (§5.1).
- The ring is a `SharedArrayBuffer` of float samples plus an `Int32Array` of
  read index, write index, underrun counters and state. The guest's Worker
  copies samples from Wasm memory into the ring during the `write` import:
  one copy, no message. [I]
- `process()` copies 128 frames out per call, writes silence and bumps the
  underrun counter when the ring is short, and publishes
  `(framesConsumed, currentFrame)` with `Atomics.store`. [I, after the
  pattern in §5.1]
- The page publishes `getOutputTimestamp()` and `outputLatency` into the
  same shared state a few times a second, since only the page can read
  them. [I]
- `performanceTime` is relative to the page's time origin, and the Worker's
  `performance.now()` to the Worker's. The host has to convert with both
  `performance.timeOrigin` values before reporting `hostTime`. [I]
- `SharedArrayBuffer` needs cross-origin isolation, which Nauta's page
  already requires (COOP `same-origin`, COEP `require-corp`). [V] `CLAUDE.md`
  (Hard constraints) [I for the general rule]
- Hidden tab: audio keeps rendering, and a page that made sound in the last
  30 seconds keeps its timers (§5.1). The guest gets no redraw events
  (§1.4), so it must keep feeding audio from a thread that does not depend
  on redraws. [I]
- Whether worker timers are throttled in hidden pages was not established.
  [I]

### 5.4 Native host

- cpal builds with cargo alone, as wgpu does for the default WebGPU host.
  [V] `WG/docs/dawn.md:24-25` (the stated reason wgpu stays the default)
- It lacks, per its overview, device-change notifications (§5.1), which the
  host would have to add per platform or do without. [I]
- cubeb has position, latency, device-change and collection-change calls
  (§5.1), and is a C library with per-platform backends. [V] [I]
- Reasonable split, mirroring wgpu/Dawn: cpal by default, cubeb behind a
  feature. [I]
- Either way the host's data callback only drains the ring and records
  `(frames, instant)`; it takes no lock the guest can hold. [I]

## 6. Clock and sync

### 6.1 Who owns the clock

The guest. It already has the media timeline, the playback rate, seeking and
buffering state; the host cannot know them without re-implementing a player.
[I]

- With audio: media time = `anchorMedia + (framesPlayed - anchorFrames) /
  sampleRate`, extrapolated from `hostTime` to now on the monotonic clock.
  This is the audio-master model. [I]
- Without audio, muted, or `Blocked`: media time runs on the monotonic
  clock. [I]
- All host timestamps must be on one clock. wasmer-gui already uses the WASI
  monotonic clock where it can (§1.4); wasmer-media should use the same and
  say so. [I]

### 6.2 Mapping video frames to vsync

- Chromium's `VideoRendererAlgorithm` "manages a queue of VideoFrames" and
  picks one per display interval: `Render(deadline_min, deadline_max,
  &frames_dropped)`. It prefers "forced integer cadence", falls back to the
  frame that "covers the most of the current render interval", then to the
  least drift. It averages over 32 frames and tolerates a glitch at most
  every 8 seconds, which "allows 29.9fps and 59.94fps in 60Hz". [V]
  https://raw.githubusercontent.com/chromium/chromium/main/media/filters/video_renderer_algorithm.h
- `requestVideoFrameCallback` reports, per presented frame:
  `presentationTime` (submitted for composition), `expectedDisplayTime`,
  `mediaTime`, `presentedFrames`, `processingDuration` (decode submit to
  frame ready), and the frame's `width` and `height`. Callbacks can fire one
  vsync late. [V] https://wicg.github.io/video-rvfc/ (draft, 2024-08-02)

What the guest needs from the hosts to do the same:

1. The interval the next frame will be on screen: predicted present time and
   refresh period. wasmer-gui has the period (§1.4) and an event timestamp,
   but no predicted present time. [V §1.4] Sources exist on each host:
   the `requestAnimationFrame` timestamp in a browser, the display link's
   target timestamp on macOS. [I]
2. The audio position snapshot (§5.2).
3. Per frame: presentation timestamp and duration in microseconds, as
   WebCodecs has them. [V]
   https://developer.mozilla.org/en-US/docs/Web/API/VideoFrame
4. Optional, for statistics: when the frame's chunk was submitted and when
   it was output, to compute `processingDuration`. [I]
5. Optional: presentation feedback (when the last presented frame actually
   reached the screen). Natively `wgpuSurfacePresent` returning approximates
   it (§1.2). [I]

Drop and repeat decisions stay in the guest, which is where
`getVideoPlaybackQuality()` is answered. [V]
`docs/plans/youtube-playback.md:66-68`

### 6.3 A/V offset

- The guest shows the frame whose interval contains
  `audioMediaTime(nextPresentTime)`, that is, the audio position projected
  to the moment the frame will be visible. `outputLatency` is already inside
  `framesPlayed` if the host reports frames *heard*; if a host can only
  report frames *handed to the device*, the guest subtracts `outputLatency`.
  The API must say which. [I]
- Bluetooth output latency is large (100-300 ms) and changes on device
  switch, so latency must be re-read after a device-change event. [I]

### 6.4 An optional host-side synchronizer

`AVSampleBufferRenderSynchronizer` is the model: "an object used to
synchronize multiple queued sample buffers to a single timeline", with
`setRate(_:time:)`, `setRate(_:time:atHostTime:)`, `currentTime()`,
`timebase` and time observers; audio and video renderers attach to it. [V]
https://developer.apple.com/documentation/avfoundation/avsamplebufferrendersynchronizer

What it would add:

- It is required by the host-composited layer (§4): if the host presents,
  the host must pick frames, so it must own the timeline.
- Video stays smooth while the guest's main thread is busy.
- Starting audio at an exact host time, and rate changes with pitch
  correction done by the host. [I]

What it costs: a second, parallel playback path in the guest, and the guest
loses per-frame control and statistics unless the host reports them. [I]

Recommendation: define the object (a timebase with rate, anchor media time
and anchor host time) and let an audio stream optionally start against it,
which is cheap. Attach video only when layer sinks exist. [I]

## 7. Encode and capture inputs, briefly

- GPU texture to encoder, browser: a `VideoFrame` is constructed from an
  `OffscreenCanvas`, `ImageBitmap`, another frame, or a pixel buffer; there
  is no constructor from a `GPUTexture`. [V]
  https://developer.mozilla.org/en-US/docs/Web/API/VideoFrame So the guest
  renders to a canvas-backed surface and the host builds the frame from the
  canvas. [I]
- Native: render into a texture backed by a native surface the encoder
  accepts. Dawn has `MultiPlanarRenderTargets` (render to NV12 planes) and
  `SharedTextureMemory` with fences exported at `EndAccess` for the
  consumer to wait on. [V] `DAWN/docs/dawn/features/multi_planar_formats.md`,
  `DAWN/docs/dawn/features/shared_texture_memory.md`
- Fallback: read back and build a frame from CPU planes. [I]
- The contract mirrors §3.3 in reverse: WebGPU mints an external image from
  a texture, and media wraps it as a frame. Reserve the name; ship later.
  [I]
- Capture: `MediaStreamTrackProcessor` gives `VideoFrame`s from a camera
  track in a dedicated worker; audio has no consensus in that spec (§4).
  Camera and microphone are a separate permissioned feature for a later
  version. [V §4] [I]

## 8. Recommended minimal output surface

Video frames (object comes from the decoder half of the API):

| Function | One line |
|---|---|
| `wmediaVideoFrameGetInfo(frame, *info)` | Coded and visible size, display size, rotation/flip, pixel format, colour space (primaries, transfer, matrix, range), timestamp and duration in µs, storage kind (CPU, GPU, opaque) |
| `wmediaVideoFrameCopyTo(frame, buffer, layout)` | CPU planes into guest memory; the universal slow path. Fails for opaque (protected) frames |
| `wmediaVideoFrameGetExternalImage(frame)` | Token naming the frame to wasmer-webgpu; valid until close |
| `wmediaVideoFrameClone(frame)` / `wmediaVideoFrameClose(frame)` | Reference management; close returns the surface to the decoder |

WebGPU extension (`webgpu_wasix.h`):

| Function | One line |
|---|---|
| `wgpuWasixQueueCopyExternalImageToTexture(queue, src, dst, size)` | GPU copy with colour conversion into the guest's RGBA texture. Always available |
| `wgpuWasixDeviceImportExternalTexture(device, desc)` | Zero-copy `WGPUExternalTexture`, valid until the frame closes. Feature-gated |
| `wgpuWasixDeviceImportExternalImagePlanes(device, image, *planes)` | Zero-copy plane textures plus matrix and range. Native only, feature-gated |
| Feature queries | `ExternalTexture`, `ExternalImagePlanes`, 10-bit planes |

Audio output:

| Function or event | One line |
|---|---|
| `wmediaAudioOutputGetDefaultFormat(*fmt)` | Preferred rate, channel count, minimum and default buffer |
| `wmediaAudioOutputCreate(desc) -> stream` | Rate, channels, layout mask, sample format (f32; s16 converted), ring capacity, latency hint, optional timebase |
| `wmediaAudioOutputWrite(stream, ptr, frames) -> accepted` | Non-blocking push into the host ring |
| `wmediaAudioOutputGetPosition(stream, *pos)` | The snapshot of §5.2: written, played, host time, latency, underruns, state |
| `wmediaAudioOutputStart` / `Pause` / `Flush` | Flush drops queued frames (seek) and reports how many were dropped |
| `wmediaAudioOutputSetVolume(stream, gain)` / `SetMuted` | Per stream |
| `wmediaAudioOutputClose(stream)` | Releases the ring and the node or device stream |
| Event `AudioOutputWritable` | Free space crossed the low-water mark the guest set |
| Event `AudioOutputStateChanged` | Running, Suspended, Blocked (needs a user gesture), Interrupted, Closed |
| Event `AudioOutputDeviceChanged` | New rate or latency; re-read position |
| Event `AudioOutputUnderrun` | First underrun since the last one reported |

Clock:

| Function | One line |
|---|---|
| `wmediaGetTime()` | The monotonic clock every media timestamp uses; documented equal to wasmer-gui's |
| wasmer-gui addition | Predicted present time and refresh interval on `WindowRedrawRequested`, behind a feature bit |

Events use the sibling scheme: `wmediaPoll(buf, cap)`, `wmediaWait(...)`
with an epoch, and an embedder waker so one guest wait covers all three
libraries. [V for the scheme] `WG/docs/architecture.md:145-153`, `:279-283`

Reserved, not in version 1: `WMediaTimebase` (§6.4), `WMediaVideoLayer`
bound to a `WGUIWindow` rectangle and fed encoded samples (§4), device
enumeration and selection, texture-to-frame for encoding (§7), HDR output
metadata.

## Implications for the wasmer-media design

1. **Ship copy-to-texture first.** It is the one output shape both hosts can
   implement now (§3.2 B). In the browser it removes every CPU copy from
   Nauta's in-tab path, which today drops 10% of frames at 480p60 (§1.1).
2. **Make zero-copy a capability, in two flavours.** External texture where
   the host has it (browser, Dawn, wgpu on Metal and DX12); plane textures
   natively. Neither is universal: browsers expose no planes, wgpu has no
   external texture on Vulkan, Graphite takes no external texture (§2, §3.1).
3. **Put the GPU-facing functions in `webgpu_wasix.h`, keyed by a token.**
   This follows the selector precedent between wasmer-gui and wasmer-webgpu
   and mirrors the web's method placement (§3.3). It needs a per-process
   external image registry both hosts can reach.
4. **wasmer-webgpu must change.** Lift the external texture binding refusal,
   create `ExternalTexture` table entries, add three imports and feature
   names, enable Dawn's shared-memory and multi-planar features internally,
   and use `create_texture_from_hal` on wgpu (§1.2, §3.3).
5. **Frames are reference-counted host objects with an explicit close.** The
   WebGPU host holds a reference until the GPU has finished with the
   surface. Limit how many frames a guest may hold, because Media Foundation
   and VA-API decoders have fixed pools and WebCodecs stalls on unclosed
   frames (§2.1, §2.3, §2.4).
6. **On Windows, plan for one GPU copy.** Copy the decoder slice into a
   shareable NV12 texture on the D3D11 device and open that on D3D12. It
   decouples the decoder pool from the renderer (§2.3). Treat this as the
   baseline until shared decoder arrays are proven.
7. **Frame metadata must carry colour and geometry itself.** Primaries,
   transfer, matrix, range, visible rect, display size, rotation, flip. The
   plane path hands the guest raw YUV, and the guest needs the matrix (§2.6).
   Offer a ready 3x4 YUV-to-RGB matrix alongside the enums.
8. **In the browser host, decode where the GPU device lives, or transfer
   frames there.** GPU objects do not cross workers, and an external texture
   dies with its frame (§2.1). The host, not the guest, should hide this.
9. **Audio is push with a host ring and a position snapshot.** No callbacks
   into the guest (§1.2). The snapshot `(framesPlayed, hostTime, latency,
   underruns, state)` is the whole basis of the guest's audio clock (§5.2).
10. **Autoplay blocking is a first-class state.** `Blocked` plus a
    state-change event, with the page script resuming on a real gesture. A
    guest browser needs this to implement its own `play()` promise semantics
    (§5.2).
11. **The browser audio host has a page half and a worker half.**
    `AudioContext` is Window-only; samples and counters travel through a
    `SharedArrayBuffer`; time bases need `timeOrigin` correction (§5.3).
    wasmer-gui already ships a page script, so the packaging pattern exists.
12. **One clock for everything.** Media timestamps, audio position times and
    wasmer-gui event times on the WASI monotonic clock (§6.1).
13. **Ask wasmer-gui for present-time prediction.** A redraw event with the
    predicted present time and refresh interval is what a cadence-aware
    frame picker needs (§6.2). Without it the guest can only assume "now
    plus one interval".
14. **Reserve the host-presented path without building it.** A layer sink
    fed encoded samples and a timebase object, both capability-gated. DRM
    and overlay-plane power savings need them, and they change who owns
    timing (§4, §6.4). The frame API must allow "opaque" frames that cannot
    be read or imported.

## Open questions

1. Windows: can a Media Foundation decoder's own texture array be opened on
   a D3D12 device (`MF_SA_D3D11_SHARED*`, shared resource tier), or is the
   copy in implication 6 always needed? Not verified.
2. Does Dawn's D3D12 or Vulkan backend expose P010 at the pinned revision?
   The feature was seen enabled only on Metal and D3D11.
3. wgpu: is external texture support on Vulkan planned, and when? The
   29.0.4 sources say DX12 and Metal only.
4. Which native host does wasmer-media target first for zero-copy: Dawn
   (complete import API) or wgpu (default, needs hand-written
   IOSurface/dmabuf import)? Nauta carries a Dawn build
   (`third_party/webgpu-dawn`).
5. How should wasmer-media resolve a WebGPU device or texture handle that
   belongs to another host library: a public lookup API on `WebGpuCtx`, or a
   registry crate both depend on?
6. Browser: is the cost of transferring a `VideoFrame` to the GPU-owner
   worker per frame measurable at 60 fps, compared with decoding in that
   worker? Not measured.
7. Browser: when exactly may a transferred frame be closed after
   `importExternalTexture` and submit? The spec only defines expiry at
   close; implementations' behaviour for in-flight GPU work was not tested.
8. Firefox: the current platform coverage of `importExternalTexture`
   (Windows only?) was taken from search summaries, not from the bugs.
9. HDR: what does a browser's external texture return for PQ or HLG video
   (extended sRGB values above 1.0, or tone-mapped)? And when will
   wasmer-webgpu windows present anything but sRGB?
10. Audio: does `framesPlayed` mean "heard" or "handed to the device" on
    each backend, and can every backend supply a host timestamp with it
    (cpal gives a predicted playback instant per callback; cubeb gives a
    position without a timestamp)?
11. Audio in hidden tabs: are a Worker's timers and `Atomics.wait` timeouts
    throttled when the page is hidden? Not established.
12. `AudioContext.playbackStats`: is it shipped in stable Chrome, and can
    the page half use it for underrun reporting instead of counting in the
    worklet?
13. wasmer-gui: can every native window system provide a predicted present
    time (Wayland presentation-time, DXGI frame statistics), or only an
    interval count?
14. Layer path in the browser: can a real `<video>` with Media Source
    Extensions be driven from the guest's Worker for all target browsers,
    and how are EME key sessions bridged to a guest that implements its own
    `MediaKeys`?
15. Should the copy path let the guest choose the destination transfer
    function and tone mapping, or always produce display-referred sRGB or
    Display P3 as the browser does?
