# wasmer-media research: Linux, Android, software codecs, the Rust ecosystem, patents and licensing

Date: 2026-11-11. Scope: the native backends that are not Apple or Windows, the
software fallback, the security posture of decoding in the host, the Rust
dependency picture, and codec licensing.

Tags: **[V]** = read in a primary source during this research; the URL or
`path:line` follows. **[I]** = inferred, or from memory, not checked.
"(secondary)" marks a [V] that was read in a news article or a search summary
and not in the vendor's own document.

Sources that could not be read (bot protection or 404), so claims that depend
on them are [I]: the FFmpeg wiki `HWAccelIntro`, Mesa's `docs/features.txt` on
gitlab.freedesktop.org, Via LA's `avcweb.pdf`, Mozilla's support page for
OpenH264, dav1d's README on code.videolan.org (the GitHub mirror was read
instead).

Local paths are relative to `<repo root>` unless
absolute. `REFS` is
`$SCRATCH/refs`.
`CARGO` is `~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f`.

---

## 0. The short version

1. Linux has no single decoder API. Three are live in 2026: VA-API (Intel, AMD;
   a community NVDEC shim for NVIDIA), V4L2 (ARM SoCs; two different
   interfaces), and Vulkan Video (all three desktop vendors, but opt-in on some
   Mesa drivers and decode-complete only since mid-2025). A host must probe and
   fall back.
2. Two of those three (VA-API, Vulkan Video) and V4L2-stateless are
   *stateless*: the client parses the bitstream and manages reference frames.
   So a Linux host needs bitstream parsers for every codec it accelerates. Only
   VideoToolbox, Media Foundation, MediaCodec and V4L2-stateful take a
   bitstream.
3. Zero-copy output on Linux is a dmabuf with a DRM format modifier. wgpu 30 can
   import one, single-plane only; wgpu 29, which wasmer-webgpu pins, cannot.
   VA-API can export NV12 as two single-plane layers, which fits that limit.
4. For audio output, cpal 0.18 (2026-08) has ALSA, PipeWire, PulseAudio, JACK,
   AAudio, CoreAudio, WASAPI and Web Audio hosts in one pure-Rust crate. cubeb
   (Firefox's library) has no PipeWire backend but has explicit position and
   latency calls.
5. H.264, HEVC and AAC still carry pool licences in 2026. AV1, VP9 and Opus are
   royalty-free by grant. The host should use OS and hardware decoders for the
   former and never compile them in by default; the royalty-free ones can be
   host-native software.
6. Decoding untrusted bitstreams in the runtime process is the one place
   wasmer-media punches through the Wasm sandbox. Browsers put every decoder in
   a sandboxed process. The runtime has a cheaper tool for software codecs that
   browsers lack: run them as Wasm.

---

## 1. Linux hardware decode

### 1.1 The APIs

| API | Hardware | Model | Client must parse bitstream | Output order | Frame export |
|---|---|---|---|---|---|
| VA-API (libva) | Intel (iHD, i965), AMD (Mesa), NVIDIA via `nvidia-vaapi-driver` | stateless: per-picture parameter and slice buffers [I] | yes [I] | decode order [I] | `vaExportSurfaceHandle` to DRM PRIME dmabuf [V] |
| V4L2 stateful | ARM SoCs with firmware decoders (Raspberry Pi, Qualcomm Venus, MediaTek, Samsung MFC) [I] | bitstream in, frames out | no | display order [V] | CAPTURE buffers as dmabuf (`VIDIOC_EXPBUF`) [I] |
| V4L2 stateless | Rockchip, Allwinner, MediaTek, i.MX8 [I] | request API: parsed headers as controls per frame [V] | yes [V] | decode order [V] | same |
| Vulkan Video | NVIDIA, AMD (RADV), Intel (ANV) | stateless: application owns DPB slots [V] | yes [V] | decode order [I] | the output is a `VkImage` on the same device; no export needed [V] |
| NVDEC (nvcuvid) | NVIDIA | parser plus decoder in the SDK [I] | no (SDK has a parser) [I] | display order via parser callbacks [I] | CUDA surface; interop to GL/Vulkan [I] |

Sources:
- V4L2 stateful: OUTPUT queue carries the bytestream, CAPTURE carries frames;
  CAPTURE buffers are returned in display order; a resolution change is
  signalled with `V4L2_EVENT_SOURCE_CHANGE`; drain is `V4L2_DEC_CMD_STOP` and
  ends at a buffer flagged `V4L2_BUF_FLAG_LAST`; seek is `STREAMOFF`/`STREAMON`
  on OUTPUT; the client must not assume a one-to-one relation between OUTPUT
  and CAPTURE buffers; timestamps are copied from OUTPUT to CAPTURE. [V]
  https://docs.kernel.org/userspace-api/media/v4l/dev-decoder.html
- V4L2 stateless: the client keeps the decoding state and supplies it with each
  request; the driver does no buffer or DPB management; reference frames are
  named by buffer timestamp; frames come back in decode order; errors are
  flagged per CAPTURE buffer and propagate to frames that reference them. [V]
  https://docs.kernel.org/userspace-api/media/v4l/dev-stateless-decoder.html
- Vulkan Video: the application keeps the DPB slot association for every
  picture; codec-specific extensions define which parsed structures accompany
  the bitstream range; decode output and DPB images either coincide or are
  distinct, and an implementation need only support one mode; format support
  must be checked per video profile with
  `vkGetPhysicalDeviceVideoFormatPropertiesKHR`. [V]
  https://docs.vulkan.org/features/latest/features/proposals/VK_KHR_video_decode_queue.html

### 1.2 VA-API export

- `vaExportSurfaceHandle(dpy, surface_id, mem_type, flags, descriptor)`. The
  call does not synchronise: `vaSyncSurface()` must run before the contents are
  read. The exported handles belong to the caller, who closes the fds. [V]
  https://raw.githubusercontent.com/intel/libva/master/va/va.h
- With `mem_type = VA_SURFACE_ATTRIB_MEM_TYPE_DRM_PRIME_2` (0x40000000) the
  descriptor is `VADRMPRIMESurfaceDescriptor`: `fourcc`, `width`, `height`,
  `num_objects`, `objects[4]{fd, size, drm_format_modifier}`, `num_layers`,
  `layers[4]{drm_format, num_planes, object_index[4], offset[4], pitch[4]}`.
  A newer `VADRMPRIME3SurfaceDescriptor` adds `flags`. [V]
  https://raw.githubusercontent.com/intel/libva/master/va/va_drmcommon.h
- Flags: `VA_EXPORT_SURFACE_READ_ONLY` (1), `WRITE_ONLY` (2), `READ_WRITE` (3),
  `VA_EXPORT_SURFACE_SEPARATE_LAYERS` (4), `VA_EXPORT_SURFACE_COMPOSED_LAYERS`
  (8). With separate layers an NV12 surface is exported as two planes (luma and
  chroma), each a layer with its own DRM format; with composed layers it is one
  NV12 object. [V] https://intel.github.io/libva/group__api__core.html
- Typical decode formats are NV12 (8-bit 4:2:0) and P010 (10-bit) [I]. WebKit's
  GStreamer port maps exactly those DRM fourccs, among others
  (`DRM_FORMAT_NV12`, `DRM_FORMAT_P010`). [V]
  `third_party/WebKit/Source/WebCore/platform/graphics/gstreamer/GStreamerCommon.cpp:2094-2116`

### 1.3 NVIDIA

- `nvidia-vaapi-driver` is a VA-API front end over NVDEC. It is decode-only,
  states that it is designed for Firefox and may misbehave elsewhere, supports
  AV1, H.264, HEVC, VP8, VP9, MPEG-2 and VC-1, needs driver series 470 or 500+,
  needs `nvidia-drm.modeset=1`, and defaults to a "direct" backend that talks
  to the kernel driver through an unstable interface (its EGL backend is broken
  from driver 525). Firefox needs `MOZ_DISABLE_RDD_SANDBOX=1` to use it. [V]
  https://raw.githubusercontent.com/elFarto/nvidia-vaapi-driver/master/README.md
- Chromium's `kVaapiOnNvidiaGPUs` feature is off by default; the comment says
  NVIDIA VA-API drivers do not support Chromium and can crash it. [V]
  https://raw.githubusercontent.com/chromium/chromium/main/media/base/media_switches.cc
- NVIDIA's proprietary driver implements Vulkan Video on Linux: H.264 and H.265
  decode from 525.47.04, AV1 decode from 535.43.24, VP9 decode from 570.123.18;
  encode H.264/H.265 from 535.43.22 and AV1 from 550.40.80. [V]
  https://blogs.igalia.com/vjaquez/vulkan-video-status/ (page dated 2026-05-22)
- Consequence: on NVIDIA the vendor-supported path is Vulkan Video (or NVDEC
  directly), not VA-API. [I]

### 1.4 Vulkan Video maturity in 2026

- Specification timeline (Vulkan SDK version in which each appeared): decode
  H.264/H.265 1.3.239; encode H.264/H.265 1.3.275; decode AV1 1.3.280; encode
  AV1 1.3.302; decode VP9 1.4.317. [V]
  https://blogs.igalia.com/vjaquez/vulkan-video-status/
- Mesa RADV (AMD): decode H.264/H.265 from Mesa 23.1.2, AV1 from 24.0.3, VP9
  from 25.2; encode H.264/H.265 from 24.1.0, AV1 from 25.2. Mesa ANV (Intel):
  decode H.264/H.265 from 23.1.2, AV1 from 25.0.0, VP9 from 25.2; encode
  H.264/H.265 from 24.3. [V] same page. The page's layout flattens the lists,
  so the codec-to-version mapping for Mesa is partly inferred from list order.
- Not always on by default. Mesa's environment documentation lists
  `RADV_EXPERIMENTAL=video_decode` and `video_encode` as enabling experimental
  video support on "GFX6-9" hardware (older AMD generations), a
  `RADV_DEBUG=novideo` switch to turn video off, and for Intel
  `ANV_DEBUG=video-decode` / `video-encode` as the flags that enable video
  support. [V] https://docs.mesa3d.org/envvars.html. Reading: RADV is on by
  default for current AMD hardware; ANV still needs the debug flag. [I]
- Frameworks: FFmpeg has Vulkan decode for H.264/H.265/AV1 since 6.1 and VP9
  since 8.0; encode H.264/H.265 since 7.1 and AV1 since 8.0. GStreamer has
  Vulkan H.264/H.265 decode since 1.24. [V] same Igalia page. GStreamer 1.28.0
  (2026-01-27) added Vulkan AV1 and VP9 decode and H.264 encode. [V]
  https://gstreamer.freedesktop.org/releases/1.28/
- Firefox 153 (due 2026-07-21) added Vulkan Video decoding on Linux, built on
  FFmpeg's Vulkan decode, off by default behind
  `media.hardware-video-decoding-vulkan.enabled`, targeting NVIDIA driver 595+;
  the same article states that Firefox disables hardware decoding for all
  NVIDIA devices on Linux otherwise. [V] (secondary)
  https://www.omgubuntu.co.uk/2026/07/firefox-vulkan-video-decoding-nvidia
- No Vulkan Video feature was found in Chromium's media switches. [V]
  https://raw.githubusercontent.com/chromium/chromium/main/media/base/media_switches.cc
- mpv has a `vulkan` hwdec that needs `--vo=gpu-next`; its default is `--hwdec=no`
  (software); `auto` uses a whitelist of methods it considers safe. [V]
  https://raw.githubusercontent.com/mpv-player/mpv/master/DOCS/man/options.rst

### 1.5 What engines do on Linux

**Chromium.**
- The documentation says VA-API is used on ChromeOS for Intel and AMD, and
  that VA-API on desktop Linux is not supported but can be enabled with flags
  and may work on some configurations. [V]
  https://chromium.googlesource.com/chromium/src/+/refs/heads/main/docs/gpu/vaapi.md
- The code says otherwise for the default: `kAcceleratedVideoDecodeLinux`
  (flag name `AcceleratedVideoDecoder`) is enabled when the build has
  `USE_VAAPI`; `kAcceleratedVideoDecodeLinuxGL` is enabled by default;
  `kAcceleratedVideoEncodeLinux` is disabled by default;
  `kVaapiIgnoreDriverChecks` (bypass the non-Intel driver blocklist) is
  disabled. [V] media_switches.cc, URL above. The two sources disagree; the
  code is the newer statement. Whether a given distribution's Chrome build
  ends up decoding in hardware was not verified.
- Chromium's V4L2 code has historically targeted ChromeOS devices and fails on
  generic distributions. [V] (secondary, search summary of a Collabora post)
  https://www.collabora.com/news-and-blog/news-and-events/driving-a-seamless-chromium-experience-on-mediatek-socs.html
- Structure: hardware decoders live in `media/gpu`, software decoders in
  `media/filters` backed by FFmpeg and libvpx; decoders are tried in the order
  the renderer factory lists them and the first to succeed is used, normally
  the hardware one. [V]
  https://raw.githubusercontent.com/chromium/chromium/main/media/README.md

**Firefox.**
- VA-API decode has been on by default for Intel and AMD since the Fedora
  package `firefox-101.0.1-4`; hardware *encoding* is not implemented. [V]
  https://fedoraproject.org/wiki/Firefox_Hardware_acceleration
- A later Mozilla bug enabled AMD by default only on Mesa 24.2 or newer. [V]
  (secondary, search summary of bug 1837140)
- Firefox decodes through FFmpeg (its log module is `FFmpegVideo`) and the
  decoder runs in the RDD process. [V] same Fedora page and the
  nvidia-vaapi-driver README.
- Firefox bundles a restricted FFmpeg build ("ffvpx") with only royalty-free
  codecs and uses the system libavcodec for H.264/AAC on Linux. [I]

**WebKitGTK / WPE (GStreamer port)**, read in this repository's checkout:
- Playback is a `playbin` or `playbin3` pipeline. [V]
  `third_party/WebKit/Source/WebCore/platform/graphics/gstreamer/MediaPlayerPrivateGStreamer.cpp:3466-3484`
- MSE: each `SourceBuffer` append runs through a private pipeline
  `appsrc ! typefind ! qtdemux|matroskademux ! appsink` per track. GStreamer is
  used as the demuxer; WebCore keeps the sample buffers. [V]
  `.../gstreamer/mse/AppendPipeline.cpp:200-274`. Playback then pulls from a
  custom source element, `WebKitMediaSrc`. [V]
  `.../gstreamer/mse/WebKitMediaSourceGStreamer.cpp:137`
- Hardware detection is by element metadata: a decoder factory whose class
  string contains `Hardware` (or a platform quirk says so) counts as hardware.
  [V] `.../gstreamer/GStreamerRegistryScanner.cpp:347-365`. The H.264 probe asks
  for constrained-baseline, baseline and high profiles. [V] same file `:568`
- WebCodecs `VideoDecoder` is one parser plus one decoder element in a harness;
  when no hardware decoder exists it logs and falls back to software. [V]
  `.../gstreamer/VideoDecoderGStreamer.cpp:101,209-230`
- The video sink is `glupload ! glcolorconvert`, and it also advertises
  `video/x-raw(memory:DMABuf)` caps unless `WEBKIT_GST_DMABUF_SINK_DISABLED` is
  set or there is no GBM render device. [V]
  `.../gstreamer/GLVideoSinkGStreamer.cpp:78-90,122-135`
- Set-top-box ports use "hole punch" quirks (Broadcom Nexus, Rialto, Westeros):
  the video goes to a hardware plane under the UI and WebKit only draws a
  transparent rectangle. [V] file list
  `third_party/WebKit/Source/WebCore/platform/gstreamer/GStreamerHolePunchQuirk*.cpp`

### 1.6 Importing decoder output into the GPU

**Vulkan.**
- `VK_EXT_image_drm_format_modifier`: a modifier is a 64-bit vendor-prefixed
  value naming a memory layout; an import creates the `VkImage` with
  `VK_IMAGE_TILING_DRM_FORMAT_MODIFIER_EXT` and an explicit modifier plus each
  plane's offset and row pitch (plane `size` must be 0); support is negotiated
  with `VkDrmFormatModifierPropertiesListEXT`; there is one modifier per image,
  not per plane; memory planes are addressed with
  `VK_IMAGE_ASPECT_MEMORY_PLANE_{0..3}_BIT_EXT`; the mapping between DRM
  fourccs and `VkFormat` is lossy in both directions. [V]
  https://docs.vulkan.org/refpages/latest/refpages/source/VK_EXT_image_drm_format_modifier.html
- Sampling a multi-planar image as YUV needs `VkSamplerYcbcrConversion`
  (core in Vulkan 1.1). [I]

**wgpu** (the native backend of wasmer-webgpu, pinned at 29.0.4 [V]
`REFS/webgpu/Cargo.toml`):
- wgpu 29.0.4 has `TextureFormat::NV12` and `P010` behind
  `Features::TEXTURE_FORMAT_NV12` / `TEXTURE_FORMAT_P010`, on DX12 and Vulkan,
  with per-plane views (`Plane0` as R8, `Plane1` as RG8). [V]
  `CARGO/wgpu-types-29.0.4/src/features.rs:1000-1021`,
  `CARGO/wgpu-types-29.0.4/src/texture/format.rs:484-485`
- wgpu does not use a YCbCr sampler conversion; the line that would request the
  feature is commented out. [V] `CARGO/wgpu-hal-29.0.4/src/vulkan/adapter.rs:418`.
  Conversion is the application's shader.
- `Features::EXTERNAL_TEXTURE` (WebGPU's `GPUExternalTexture`) is implemented
  on DX12 and Metal only, and described as in progress. [V]
  `CARGO/wgpu-types-29.0.4/src/features.rs:1028-1038`
- wgpu 29 enables `VK_KHR_external_memory_fd` and `VK_EXT_external_memory_dma_buf`
  when present but has no dmabuf import call; only `texture_from_raw` and
  `texture_from_d3d11_shared_handle`. [V]
  `CARGO/wgpu-hal-29.0.4/src/vulkan/device.rs:406,544`,
  `adapter.rs:1296-1303`
- wgpu 30.0.1 adds `Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF` and
  `wgpu_hal::vulkan::Device::texture_from_dmabuf_fd(fd, desc, drm_modifier,
  stride, offset)`. Its documentation says it supports single-plane dmabufs
  only. Vulkan takes ownership of the fd on success. [V]
  `CARGO/wgpu-types-30.0.1/src/features.rs:1232-1246`,
  `CARGO/wgpu-hal-30.0.1/src/vulkan/device.rs:513-600`
- wasmer-webgpu's README says external textures are provided by neither host
  yet. [V] `REFS/webgpu/README.md:224-233`. `webgpu.h` declares
  `WGPUExternalTexture` and says its creation is implementation-dependent and
  not defined in the header. [V] `REFS/webgpu/include/webgpu/webgpu.h:233-235`
- A fit: `VA_EXPORT_SURFACE_SEPARATE_LAYERS` yields an R8 layer and a GR88
  layer, each a single-plane image with its own offset and pitch (often in the
  same dmabuf object). Two calls to `texture_from_dmabuf_fd` (duplicating the
  fd for the second) give an R8 and an RG8 texture, which is the shape this
  repository's renderer already consumes (plane textures that Graphite
  converts when sampling). [I] for the combination; the parts are [V] above and
  `docs/plans/youtube-playback.md:187-191`. Whether every driver accepts R8 and
  GR88 with the decoder's modifier was not verified.

**GL.** `EGL_EXT_image_dma_buf_import` creates an `EGLImage` from up to three
planes (`EGL_DMA_BUF_PLANEn_FD_EXT`, `_OFFSET_EXT`, `_PITCH_EXT`), a
`EGL_LINUX_DRM_FOURCC_EXT`, and optional hints for colour space (BT.601, 709,
2020), range (full or narrow) and chroma siting. EGL does not take ownership of
the fds; the application closes them. [V]
https://registry.khronos.org/EGL/extensions/EXT/EGL_EXT_image_dma_buf_import.txt.
Modifiers need the companion `_modifiers` extension. [I]

**Vulkan Video output** needs no import at all when the decoder runs on the
renderer's `VkDevice`: the frame is already a `VkImage`. The Rust crate
`gpu-video` does this and returns a `VideoTexture` wrapping `wgpu::Texture`s
for the NV12 planes. [V]
https://raw.githubusercontent.com/software-mansion/smelter/master/gpu-video/README.md

### 1.7 GStreamer as the single Linux abstraction

For:
- One API over VA-API (`vah264dec`, `vah265dec`, `vaav1dec`, `vavp8dec`,
  `vavp9dec`, plus encoders and `vapostproc`) [V]
  https://gstreamer.freedesktop.org/documentation/va/index.html, Vulkan Video,
  V4L2 (stateful and stateless) and software decoders, with caps negotiation
  doing the probing. [I]
- It is what WebKitGTK/WPE ship on, including MSE and WebCodecs (section 1.5).
- Rust bindings are first-party and current: `gstreamer` 0.25.4 (2026-09-21),
  MIT or Apache-2.0, feature flags up to `v1_30`. [V]
  https://crates.io/api/v1/crates/gstreamer
- It moves the codec-licensing burden to whoever installed the plugins. [I]

Against:
- A system dependency with a plugin registry: what decodes depends on which
  plugin packages are installed. `gstreamer-vaapi` was removed in 1.28; the
  `va` elements live in the "bad" plugin set. [V]
  https://gstreamer.freedesktop.org/releases/1.28/ and the `va` page above.
- Distribution policy varies: Fedora ships Mesa without H.264/HEVC VA-API
  support and points users to a third-party repository. [I] (seen in a search
  summary; the Fedora page that was fetched does not say it)
- Flatpak: the freedesktop runtime 25.08 replaced the `openh264` and
  `ffmpeg-full` extensions with one auto-installed `codecs-extra` extension and
  dropped `intel-vaapi-driver` in favour of `intel-media-driver`. [V]
  (secondary) https://discourse.flathub.org/t/freedesktop-sdk-25-08-0-released/10399
- GLib main loop, its own threads, its own clock and buffer pools: a second
  runtime inside the host. Mapping a WebCodecs-shaped "one chunk in, frames
  out" call onto it needs a harness like WebKit's `GStreamerElementHarness`
  ([V] `VideoDecoderGStreamer.cpp:27,230`). [I] for the cost assessment.
- LGPL; static linking into a single-binary CLI is impractical. [I]

Assessment: GStreamer is a reasonable *optional* backend (`gstreamer` cargo
feature) for distributions that already depend on it, and a poor *default* for
a single-binary runtime. [I]

### 1.8 Which Linux backend first

1. **VA-API first.** It covers Intel and AMD, the two vendors Firefox enables
   by default (section 1.5), exports dmabufs with a documented descriptor
   (1.2), and has a Rust stack: `cros-libva` 0.0.13 (BSD-3-Clause, safe libva
   bindings) and `cros-codecs` 0.0.6 (BSD-3-Clause; VA-API decode for H.264,
   H.265, VP8, VP9, AV1; VA-API encode for H.264, VP9, AV1; V4L2 stateful
   encode; V4L2 decode listed as planned; Linux only). [V]
   https://crates.io/api/v1/crates/cros-libva,
   https://crates.io/api/v1/crates/cros-codecs,
   https://raw.githubusercontent.com/chromeos/cros-codecs/main/README.md.
   Note the release dates: cros-codecs 2025-06-18, cros-libva 2024-12-06; the
   crates.io releases lag the repository. [V] same.
2. **Vulkan Video second.** It is the only vendor-supported route on NVIDIA,
   needs no dmabuf round trip when it shares the renderer's device, and is the
   same code on Windows. The Rust crate `gpu-video` 0.5.0 (2026-11-10, MIT,
   formerly `vk-video`) decodes H.264 only; H.265 and AV1 decode are planned;
   it encodes H.264 and H.265. [V] https://crates.io/api/v1/crates/gpu-video
   and its README above. YouTube's VP9 and AV1 would need new work.
3. **V4L2 third**, for ARM boards. Stateful is a small amount of code (no
   parser). Stateless needs the same parsers as VA-API. [I]
4. **NVDEC directly: skip.** Proprietary SDK headers, and Vulkan Video covers
   the hardware. [I]

---

## 2. Linux audio output

### 2.1 The servers

- PipeWire is the default sound server on current desktop distributions and
  serves PulseAudio clients (`pipewire-pulse`), ALSA clients (an ALSA plugin)
  and JACK clients. [I]
- PipeWire's native stream clock: `pw_stream_get_time_n()` fills `struct
  pw_time { now, rate, ticks, delay, queued, buffered, queued_buffers,
  avail_buffers, size }`. `now` is the monotonic time of the snapshot, `ticks`
  the graph position, `delay` the time until the next sample reaches the device
  (filters and hardware included, queued buffers excluded; it can be
  negative), `queued` what the stream has queued, `buffered` what sits in the
  resampler. The documentation gives the formula for total playback delay:
  `buffered/samplerate + queued/app_rate + (delay - elapsed) * rate`. Valid
  only in the STREAMING state. [V]
  https://docs.pipewire.org/structpw__time.html
- PulseAudio exposes `pa_stream_get_latency` / `pa_stream_get_time`; ALSA
  exposes `snd_pcm_delay` and status timestamps. [I]

### 2.2 cpal and cubeb in 2026

**cpal** 0.18.2 (2026-08-16), Apache-2.0. [V] https://crates.io/api/v1/crates/cpal
- Hosts: Linux/BSD default ALSA, optional JACK, PipeWire, PulseAudio; Android
  AAudio; macOS/iOS CoreAudio; Windows WASAPI, optional ASIO; WebAssembly Web
  Audio, optional AudioWorklet. [V]
  https://raw.githubusercontent.com/RustAudio/cpal/master/README.md
- Feature flags: `asio`, `audioworklet`, `custom` (user-defined hosts), `jack`,
  `pipewire`, `pulseaudio`, `realtime`, `realtime-dbus` (rtkit), `wasm-bindgen`.
  [V] same.
- Minimums: Rust 1.85 (1.88 for the PulseAudio host), PipeWire 0.3.53, Android
  API 26, macOS 14.2, Windows 10. The `audioworklet` host needs nightly Rust,
  atomics and cross-origin isolation. [V] same.
- Buffer size: `BufferSize::Default` on ALSA can be one PipeWire quantum (about
  1024 frames) or very large on misconfigured devices; `BufferSize::Fixed(n)`
  requests a size. [V] same.
- The data callback carries a timestamp pair (callback instant, predicted
  playback instant). [I]

**cubeb** (crate 0.38.0, 2026-08-18, ISC). [V] https://crates.io/api/v1/crates/cubeb
- Backends by tier: PulseAudio (Rust), AudioUnit (Rust), WASAPI, AAudio and
  OpenSL are tier 1; OSS, sndio, Sun tier 2; ALSA, JACK, WinMM, AudioTrack
  tier 3. No PipeWire backend is listed. [V]
  https://raw.githubusercontent.com/mozilla/cubeb/master/README.md
- Clock and latency API: `cubeb_stream_get_position` (frames played),
  `cubeb_stream_get_latency` (frames; some backends return not-supported),
  `cubeb_get_min_latency`, `cubeb_get_preferred_sample_rate`,
  `cubeb_stream_register_device_changed_callback`; formats are S16 and
  float32; states are started, stopped, drained, error. [V]
  https://raw.githubusercontent.com/mozilla/cubeb/master/include/cubeb/cubeb.h
- It is a C/C++ library with Rust backends; it needs CMake to build. [I]

Assessment: cpal is the better default for the host crate: pure Rust, one
crate for every native target and for the browser, and a `custom` host for a
test sink. cubeb has the more explicit latency interface and Firefox's
production mileage, but on a PipeWire desktop it runs through the PulseAudio
compatibility server. [I]

### 2.3 What the guest needs from an audio output, whatever the backend

- Every native API above is callback-driven on a high-priority thread. A Wasm
  guest cannot be called on that thread without stalling it. The host should
  own a lock-free ring per stream; the guest writes PCM, the callback reads.
  [I] (This is also the AudioWorklet-plus-shared-ring shape in a browser.)
- For A/V sync the guest needs a clock triple, sampled atomically: frames
  played, the monotonic time of that sample, and the output latency. PipeWire
  (`pw_time`), cubeb (`get_position`, `get_latency`) and AAudio
  (`AAudioStream_getTimestamp` [I]) all provide it.
- Underruns and device changes are events: AAudio reports disconnects through
  an error callback and requires the stream to be closed and reopened from
  another thread; a reopened stream may have a different burst size. [V]
  https://developer.android.com/ndk/guides/audio/aaudio/aaudio

---

## 3. Android and iOS in brief

### 3.1 AMediaCodec (NDK)

- Async mode: `AMediaCodec_setAsyncNotifyCallback` (API 28) with
  `AMediaCodecOnAsyncNotifyCallback { onAsyncInputAvailable,
  onAsyncOutputAvailable, onAsyncFormatChanged, onAsyncError }`. In async mode
  the dequeue calls are errors; after `AMediaCodec_flush` the client must call
  `AMediaCodec_start` to resume; callbacks fire on one NDK-internal thread. [V]
  https://android.googlesource.com/platform/frameworks/av/+/refs/heads/main/media/ndk/include/media/NdkMediaCodec.h
- Output: `AMediaCodec_configure(codec, format, surface, crypto, flags)`;
  `AMediaCodec_releaseOutputBuffer(idx, render)` and
  `AMediaCodec_releaseOutputBufferAtTime` render to the configured surface;
  `AMediaCodec_setOutputSurface` (API 21 in the header) works only if the codec
  was configured with a surface. Encoder input can be a surface
  (`AMediaCodec_createInputSurface`, API 26). `AMediaCodec_setParameters`
  (API 26) may silently fail. [V] same.
- The platform documentation: use a Surface for raw video because it avoids
  mapping and copying; raw frames are then normally inaccessible except through
  `ImageReader`; holding input or output buffers may stall the codec; adaptive
  playback (resolution change without reconfiguring) is only active when
  decoding onto a Surface. [V]
  https://developer.android.com/reference/android/media/MediaCodec
- Codec-specific data: `csd-0` = SPS and `csd-1` = PPS for H.264, `csd-0` =
  VPS+SPS+PPS for HEVC, each with Annex B start codes; AAC `csd-0` is the
  decoder-specific info from ESDS; VP9 and AV1 configuration records are
  optional. [V] same. (VideoToolbox, by contrast, takes the `avcC` record and
  length-prefixed samples: [V] `tools/wasix/browser-page/native-media.rs:11-17`.)
- Instances: `getMaxSupportedInstances()` (API 23) is an upper-bound hint; the
  number that can actually run may be lower and depends on resources at the
  time. [V]
  https://developer.android.com/reference/android/media/MediaCodecInfo.CodecCapabilities
- Zero-copy: `AImageReader_newWithUsage` produces an `ANativeWindow`
  (`AImageReader_getWindow`) for the codec, and each `AImage` yields an
  `AHardwareBuffer` (`AImage_getHardwareBuffer`). [V]
  https://developer.android.com/ndk/reference/group/media. Vulkan imports it
  with `VK_ANDROID_external_memory_android_hardware_buffer`
  (`VkImportAndroidHardwareBufferInfoANDROID`,
  `vkGetAndroidHardwareBufferPropertiesANDROID`); formats without a Vulkan
  equivalent use `VkExternalFormatANDROID` and are sampled through a sampler
  Y'CbCr conversion; host-visible mapping of imported buffers is not required.
  [V]
  https://docs.vulkan.org/refpages/latest/refpages/source/VK_ANDROID_external_memory_android_hardware_buffer.html
- Secure decoders are requested with `FEATURE_SecurePlayback` (API 21) and
  their output cannot be read back. [V] (first half) MediaCodec page; [I]
  (second half).

### 3.2 AAudio

- Introduced in Android O (API 26). Streams are built with
  `AAudioStreamBuilder`; data moves either through blocking or non-blocking
  `AAudioStream_write` or through a data callback on a high-priority thread.
  Formats: `PCM_I16`, `PCM_FLOAT`, `PCM_I24_PACKED`, `PCM_I32`. Performance
  modes: none, low latency, power saving; the guide recommends power saving
  for streaming playback. Buffer size is tuned in bursts
  (`AAudioStream_getFramesPerBurst`, `AAudioStream_setBufferSize`,
  `AAudioStream_getXRunCount`). Google recommends the Oboe wrapper, which falls
  back to OpenSL ES. [V]
  https://developer.android.com/ndk/guides/audio/aaudio/aaudio
- cpal's Android host is AAudio. [V] cpal README, URL above.

### 3.3 What Android would stress in the API

1. **Surface-bound output.** The efficient path renders to a Surface chosen at
   configure time. An API that only returns "a frame object the guest later
   uploads" forces the slow path. The decoder configuration needs an optional
   output target, and the frame needs a "present at time T" operation.
2. **Codec-owned buffer pools.** Frames must be released promptly and
   explicitly, and the number a guest may hold is bounded. (WebCodecs has the
   same rule with `VideoFrame.close()`. [I])
3. **Instance limits and reclamation.** Configure can fail for lack of
   resources, and a running codec can be taken away. Both must be ordinary,
   recoverable results.
4. **Format changes arrive asynchronously** (`onAsyncFormatChanged`); frames
   must describe themselves.
5. **Two bitstream framings** (Annex B plus csd buffers here, `avcC` plus
   length prefixes on Apple): the ABI should take the WebCodecs form and the
   host should convert.

### 3.4 iOS

Same VideoToolbox, AudioToolbox and CoreAudio as macOS. [I] Differences: an
`AVAudioSession` category must be set before output; decoding stops in the
background; hardware decoder sessions are invalidated on backgrounding (the
macOS sleep/wake case in `docs/plans/youtube-playback.md:118-120` is the same
mechanism). [I] A Wasm runtime on iOS cannot JIT, so guest-side software
decoding is far slower there and OS decoders matter more. [I]

---

## 4. Software codecs

### 4.1 Inventory

| Codec | Library | Licence | Patent position | Rust access |
|---|---|---|---|---|
| AV1 decode | dav1d | BSD 2-clause; supports all AV1 features and bit depths; asm for AVX2, SSSE3, ARMv8, ARMv7 [V] https://raw.githubusercontent.com/videolan/dav1d/master/README.md | AOM royalty-free licence (5.3) | `dav1d` 0.11.1, MIT bindings [V] https://crates.io/api/v1/crates/dav1d |
| AV1 decode | rav1d | BSD-2-Clause Rust port of dav1d; about 5% slower; shares dav1d's assembly; exposes the dav1d C API, Rust API planned [V] https://www.memorysafety.org/blog/rav1d-perf-bounty/ , https://raw.githubusercontent.com/memorysafety/rav1d/main/README.md | same | `rav1d` 1.1.0 (2025-05-07) [V] https://crates.io/api/v1/crates/rav1d |
| VP9 decode | libvpx; FFmpeg's native `vp9` | BSD-3 [I]; LGPL | Google royalty-free grant (5.3) | via FFmpeg bindings; no maintained pure-Rust VP9 decoder known [I] |
| H.264 decode/encode | OpenH264 | BSD source; README lists Constrained Baseline only for both encoder and decoder, single-threaded decode [V] https://raw.githubusercontent.com/cisco/openh264/master/README.md. Newer releases decode Main and High [I, unverified; a 2014 Mozilla post said High was missing] | Cisco pays only for its own binary (5.2) | `openh264` 0.9.10 (2026-11-10), features `source` (default) and `libloading` [V] https://crates.io/api/v1/crates/openh264 |
| H.264 decode | FFmpeg `h264` | LGPL 2.1+ | royalty-bearing (5.1) | `ffmpeg-next`, `rsmpeg` |
| HEVC decode | libde265; FFmpeg `hevc` | LGPL (version not stated in README); Main, Main 10, range extensions; SSE/AVX2/AVX-512; README quotes about 150 fps at 1080p on a 4-core 2011 desktop CPU [V] https://raw.githubusercontent.com/strukturag/libde265/master/README.md | royalty-bearing, several pools (5.1) | via FFmpeg |
| Opus | libopus | BSD 3-clause | royalty-free grants (5.3) | `opus` 0.4.0 (2026-08-23) [V] https://crates.io/api/v1/crates/opus ; `audiopus` [I] |
| AAC-LC | FFmpeg native `aac`; Symphonia | LGPL; MPL-2.0 | Via LA pool still licensed (5.1) | `symphonia` feature `aac` |
| HE-AAC | FFmpeg native; fdk-aac | LGPL; Fraunhofer licence with no patent grant (5.4) | same | `fdk-aac` 0.8.0 (bindings, MIT) [V] https://crates.io/api/v1/crates/fdk-aac |
| MP3, FLAC, Vorbis, ALAC, PCM | Symphonia | MPL-2.0 | expired or free [I] | `symphonia` 0.6.1 (2026-08-13) [V] https://crates.io/api/v1/crates/symphonia |
| AV1 encode | rav1e; SVT-AV1 | BSD-2-Clause; BSD-3 plus AOM licence [I] | royalty-free | `rav1e` 0.8.1 [V] https://crates.io/api/v1/crates/rav1e |
| H.264 encode | x264; OpenH264 | GPL (FFmpeg's checklist names libx264 as a GPL library to avoid in LGPL builds [V] https://ffmpeg.org/legal.html); BSD | royalty-bearing | `openh264` |

Symphonia's own status table: AAC-LC "great"; HE-AAC and HE-AACv2 listed with
feature names but no status (not implemented); Opus listed with no status;
FLAC, MP3, Vorbis, PCM "excellent"; demuxers for ISO/MP4, MKV/WebM, OGG, WAV;
performance within about 15% of FFmpeg; SIMD off by default. [V]
https://raw.githubusercontent.com/pdeljanov/Symphonia/master/README.md. The
0.6.1 feature list has no `opus` feature. [V] crates.io URL above. So Symphonia
does not cover Opus or HE-AAC today.

### 4.2 Where software codecs should live

Measured in this repository: FFmpeg's H.264 decoder compiled to WASIX, under
Wasmer 7.4 on an Apple M-series laptop, decodes 1080p High profile at 135 fps
(Cranelift) or 169 fps (LLVM) on one thread and 449 or 537 fps on four; 720p at
311/351 fps on one thread. `wasixcc` auto-vectorises the C code with Wasm SIMD;
FFmpeg has hand-written Wasm SIMD only for HEVC. [V]
`docs/plans/youtube-playback.md:131-141`. End to end, a 1080p60 clip cost 46%
of a core with FFmpeg in the guest against 21-22% with VideoToolbox and 14.6%
in Chrome. [V] `docs/plans/youtube-playback.md:175-184`

Reading those numbers [I]:
- H.264 up to 1080p60 is viable in the guest today with 2.2x to 2.8x headroom
  on one thread. 4K60 (four times the pixels) is not, without threads.
- AV1 and VP9 are the weak case for Wasm. dav1d's speed comes from its
  hand-written assembly (rav1d shares it [V] above), none of which exists for
  Wasm. A C-only dav1d under Wasm SIMD128 will be several times slower than
  native. YouTube above 1080p is VP9 or AV1 only [I], so 1440p and 4K need a
  native or hardware decoder.

The three placements:

| Placement | Speed | Sandbox | Who carries the codec licence | Same binary everywhere |
|---|---|---|---|---|
| Host, OS or hardware decoder | best | OS service or driver; outside Wasm | OS or hardware vendor | no (per-OS backends) |
| Host, native software (dav1d, libopus, Symphonia; optionally FFmpeg) | native | host process unless isolated (section 6) | whoever distributes the host binary | no, but one crate |
| Guest, software compiled to Wasm (the guest ships FFmpeg, as Nauta does [V] `docs/plans/youtube-playback.md:104-105`) | 0.3x to 0.6x native for C codecs; worse for asm-dependent ones [I] | the Wasm sandbox | whoever distributes the guest | yes |

A fourth placement worth designing for: **host-loaded Wasm codec modules.**
The host instantiates a codec (for example dav1d or FFmpeg built for WASIX) as
its own Wasm instance and serves the same ABI from it. This keeps the guest
simple (one API, no bundled codecs), keeps the bitstream parser inside a
sandbox, and makes the codec a separately distributed package with its own
licence. Firefox does the equivalent for small libraries with RLBox: Graphite,
Hunspell, Ogg, Expat and Woff2 are compiled to WebAssembly and back to native
code so that they run sandboxed in-process. [V]
https://hacks.mozilla.org/2021/12/webassembly-and-back-again-fine-grained-sandboxing-in-firefox-95/

### 4.3 What the API must let a guest tell and choose

- WebCodecs has `hardwareAcceleration: "no-preference" | "prefer-hardware" |
  "prefer-software"` on the configuration, and `isConfigSupported()` answers
  yes or no without saying which kind it would be. [I] (covered by the
  WebCodecs report)
- A guest that bundles its own software decoder needs more: it must know that
  the host has *nothing better than software* before it decides to use its own,
  and it must be able to refuse a host software decoder that is slower than its
  own. The local stack already encodes this decision by hand: hardware device
  if the embedder mounts one and it accepts the stream, else FFmpeg in the
  guest. [V] `docs/plans/youtube-playback.md:106-108,125-126`
- So the support query should return a class, not a boolean: `hardware`
  (OS/GPU decoder), `software` (host-provided, native or Wasm), `none`; plus
  whether output can be a GPU texture without a copy, and an instance-limit
  hint where the platform has one (Android, section 3.1).
- WebKit's GStreamer port makes the same distinction internally: a codec lookup
  returns both `isSupported` and `isUsingHardware`, and callers can require
  hardware for chosen content types. [V]
  `third_party/WebKit/Source/WebCore/platform/graphics/gstreamer/GStreamerRegistryScanner.cpp:342-372,956-968`

---

## 5. Patents and licensing

Not legal advice; these are the published terms as read on 2026-11-11.

### 5.1 The royalty-bearing codecs

**AVC/H.264 (Via LA).** [V] https://www.via-la.com/licensing-2/avc-h-264/
- Codec units (a decoder, an encoder, or one of each), per legal entity per
  year: units 1 to 100,000 free; 100,001 to 5,000,000 at $0.20; above that
  $0.10. Enterprise cap $9.75M per year from 2017.
- The same schedule applies to codecs incorporated in a PC operating system at
  the time of sale. This is the category OS vendors pay under.
- Title-by-title content: 12 minutes or less is free; longer titles the lower
  of 2% or $0.02.
- New in 2026, for licensees that were not licensed at the end of 2025:
  streaming tiers of $4.5M, $3.375M and $2.25M per year for the largest OTT,
  FAST, social and cloud-gaming platforms, and $100K for small ones. Existing
  licensees keep the old terms. [V] same page, and (secondary)
  https://www.streamingmedia.com/Articles/News/Online-Video-News/H.264-Streaming-Fees-What-Changed-Whos-Affected-and-What-It-Means-173935.aspx
- Expiry: a community-maintained list says the High-profile patents have
  expired everywhere except the United States, Brazil and Malaysia; listed US
  patents run to 2027-01-16, 2027-02-11, 2027-08-09, 2027-09-09 and
  2030-11-26; the last Brazilian one to 2030-11-10. [V] (secondary)
  https://meta.wikimedia.org/wiki/Have_the_patents_for_H.264_MPEG-4_AVC_expired_yet%3F
- Whether a distributor under 100,000 units a year must still sign the licence
  to benefit from the free tier: [I] yes, the tier is a term of the licence.

**HEVC.** [V] https://www.via-la.com/licensing-2/hevc-vvc/hevc-vvc-license-fees/
- The former Via LA HEVC/VVC pool was acquired by Access Advance on 2025-12-15
  and is now administered as "VCL Advance". Units 1 to 100,000 free; above that
  $0.30 in region 1 (US, Canada, Europe, Japan, Korea and others) and $0.20
  elsewhere; enterprise cap $30M per year.
- Access Advance's own HEVC Advance pool is separate, with its own royalties;
  its rates were to rise on 2026-01-01, with new licensees joining by
  2026-06-30 keeping the old rates. [V] (secondary)
  https://accessadvance.com/2026/01/27/access-advance-extends-hevc-advance-rate-increase-deadline/
  Its per-unit rates were not read. [I]
- Chromium lists H.265 as limited to Google Chrome and requiring hardware
  support; it ships no software HEVC decoder. [V]
  https://www.chromium.org/audio-video/

**AAC (Via LA).** [V] https://www.via-la.com/licensing-2/aac/aac-license-fees/
- Per consumer decoder or encoder unit: $0.98 for the first 500,000 a year,
  falling in steps to $0.10 above 75 million. No free tier.
- A one-time initial fee of $15,000 ($1,000 for entities with at most 15
  employees and under $1M revenue).
- No fee for distributing AAC bitstreams.
- AAC-LC's patents are widely believed to have expired; no authoritative 2026
  source confirming it was found, and Via LA still publishes a current patent
  list and requires licences from decoder makers. [V] that no confirmation was
  found; the belief itself is [I].
- AAC is therefore the costliest codec to compile into a host, per unit.

### 5.2 The Cisco OpenH264 arrangement

- Cisco's AVC licence covers the *binary Cisco distributes*, on four
  conditions: the binary is downloaded separately onto the end user's device
  and not bundled with the third party's software; the user can enable and
  disable it; the product shows a notice naming Cisco as the provider of the
  codec; and the licence text is reproduced in the product's licensing
  information. [V] https://www.openh264.org/BINARY_LICENSE.txt
- Building OpenH264 from source is not covered; the builder owes the fees. [V]
  https://www.openh264.org/faq.html
- Mozilla's stated reason for using it: H.264 implementations are subject to a
  royalty-bearing licence and Firefox, as an open-source project, cannot ship
  one directly, so Firefox downloads Cisco's plugin. It is used for WebRTC;
  recent Fedora documentation says it does not provide general H.264 playback.
  [V] (secondary, search summary of Mozilla's support article and Fedora docs)
- The Rust `openh264` crate has a `libloading` feature for loading that binary
  at run time instead of compiling the source. [V] crates.io URL in 4.1.
- Fit for wasmer-media: legally workable as an opt-in, downloaded fallback;
  technically weak, because the README promises only Constrained Baseline and
  single-threaded decoding, and YouTube's H.264 is Main and High. [V] README;
  [I] for YouTube's profiles.

### 5.3 The royalty-free codecs

- **AV1**: the AOM Patent License 1.0 grants a perpetual, worldwide, no-charge,
  royalty-free licence to necessary claims for encoders and decoders, from each
  licensor, on condition of reciprocity, and terminates for a licensee that
  sues over an implementation. [V] https://aomedia.org/license/patent-license/
- **VP8/VP9**: Google's additional IP grant for WebM is perpetual, worldwide,
  no-charge and royalty-free for the WebM implementations Google distributes,
  with termination on patent litigation. [V]
  https://www.webmproject.org/license/additional/
- **Opus**: RFC 6716; BSD reference code; royalty-free grants from Xiph,
  Broadcom and Microsoft (the former Skype patents), with defensive
  termination; four other companies filed IPR disclosures with potentially
  royalty-bearing terms, which the project says, on counsel's advice, are not
  needed to implement Opus. [V] https://opus-codec.org/license/

### 5.4 Copyright licences of the implementations

- **FFmpeg**: LGPL 2.1 or later; optional parts are GPL 2 or later and make the
  whole GPL. The project's LGPL checklist: build without `--enable-gpl` and
  `--enable-nonfree`, link dynamically, ship the exact source and the
  configure line, do not use GPL libraries such as libx264. On patents the
  project says it does not know and is not qualified to answer, and notes that
  patent holders do approach commercial users. [V] https://ffmpeg.org/legal.html
- This repository builds FFmpeg 9.0.2 as LGPL with only the H.264 and AAC
  decoders, for the guest. [V] `docs/plans/youtube-playback.md:104-105`
- The Rust wrappers: `ffmpeg-next` 9.1.0 (2026-11-11, WTFPL) has `build`,
  `static`, `build-license-gpl`, `build-license-nonfree`,
  `build-license-version3` and `build-lib-*` features (among them dav1d,
  fdk-aac, openh264, opus, vpx, x264, x265). `rsmpeg` 0.18.0+ffmpeg.8.0
  (2025-08-24, MIT) has `link_system_ffmpeg` and `link_vcpkg_ffmpeg`. [V]
  https://crates.io/api/v1/crates/ffmpeg-next ,
  https://crates.io/api/v1/crates/rsmpeg
- **fdk-aac**: Fraunhofer's own licence. Redistribution is allowed without
  copyright fees; binaries must come with source; modified versions must be
  renamed; it grants no patent licence and limits use to purposes covered by
  one. [V] https://raw.githubusercontent.com/mstorsjo/fdk-aac/master/NOTICE.
  FFmpeg classes it as non-free, so a build with it cannot be redistributed. [I]
- **Symphonia**: MPL-2.0 (file-level copyleft; static linking is fine). [V]
- **dav1d**, **rav1d**, **rav1e**, **libopus**, **OpenH264 source**:
  BSD-style. [V] in 4.1 and 5.3.

### 5.5 What browsers ship, and why OS decoders shift the burden

- Chromium the project: open codecs only (AV1, VP8, VP9; Opus, Vorbis, FLAC,
  MP3, PCM). Google Chrome adds H.264, AAC (Main, LC, HE), xHE-AAC where the OS
  supports it, and HEVC where hardware supports it, selected with
  `proprietary_codecs = true` and `ffmpeg_branding = "Chrome"`. [V]
  https://www.chromium.org/audio-video/ and the VA-API doc in 1.5.
- Electron ships Chromium's FFmpeg with the proprietary codecs enabled by
  default, and offers a build without them. [I] (the page fetched did not cover
  it)
- Firefox ships no H.264 or AAC software decoder; it uses OS decoders (Media
  Foundation, VideoToolbox/AudioToolbox, MediaCodec), system FFmpeg on Linux,
  and Cisco's binary for WebRTC. [I] apart from the Cisco part in 5.2.
- Why this works: the pool licences charge per codec unit shipped. An OS vendor
  pays under the "incorporated in a PC operating system" schedule (5.1), and a
  hardware decoder is paid for by the chip or device maker [I]. An application
  that calls `VTDecompressionSession`, an MFT, `AMediaCodec` or VA-API ships no
  codec unit of its own. [I]
- On Linux there is no licensed OS decoder. Hardware decode through VA-API or
  Vulkan Video uses the GPU's decoder; software H.264/AAC comes from whatever
  FFmpeg or GStreamer the distribution or user installed. Distributions differ
  on what they ship (1.7). [I]

---

## 6. Security posture

### 6.1 The exposure

A media decoder parses attacker-controlled bytes in a memory-unsafe language.
The current local stack documents the exposure plainly: the page's bitstream is
parsed by VideoToolbox in the launcher process and its decoder service, outside
the Wasm sandbox. [V] `docs/plans/youtube-playback.md:121-122`,
`tools/wasix/browser-page/native-media.rs:8-9`. A host API for media makes that
exposure a property of every Wasmer embedder that enables it.

### 6.2 What browsers do

**Chromium.**
- The Rule of 2: of untrustworthy input, an unsafe implementation language and
  high privilege, code may combine at most two. The GPU process counts as high
  privilege. Remedies: a memory-safe language, a sandboxed utility process, or
  normalising the input to a simpler format first. [V]
  https://chromium.googlesource.com/chromium/src/+/refs/heads/main/docs/security/rule-of-2.md
- Sandbox types: `kService` hosts computation-only services such as decoders
  and is the preferred type; `kGpu` hosts the GPU service, which talks to
  drivers that do not expect untrusted input; `kHardwareVideoDecoding` (built
  when out-of-process video decoding is enabled) protects processes that do
  hardware decode and currently uses the GPU sandbox policy;
  `kHardwareVideoEncoding` likewise, with a tighter policy planned; `kAudio`
  is the audio service; `kCdm` hosts content decryption modules. [V]
  https://raw.githubusercontent.com/chromium/chromium/main/sandbox/policy/mojom/sandbox.mojom
- Software decoders (FFmpeg, libvpx, dav1d) run in the renderer's sandbox;
  hardware decoders run in the GPU process or, with out-of-process video
  decoding, in a dedicated utility process. [I] for the placement; the
  directory split is [V] in 1.5.

**Firefox.**
- The RDD (remote data decoder) process exists to run media decoders in their
  own sandboxed process. The GPU process is not sandboxed and hosts Media
  Foundation on Windows when available. [V]
  https://firefox-source-docs.mozilla.org/dom/ipc/process_model.html
- Utility-process sandbox kinds include `GENERIC_UTILITY`,
  `UTILITY_AUDIO_DECODING_APPLE_MEDIA` (builds with Apple media),
  `UTILITY_AUDIO_DECODING_WMF` (Windows) and `MF_MEDIA_ENGINE_CDM`: audio
  decoding has its own process, split by which OS framework it needs. [V]
  https://raw.githubusercontent.com/mozilla-firefox/firefox/main/ipc/glue/UtilityProcessSandboxing.h
- Third-party drivers break sandboxes: the NVIDIA VA-API shim needs the RDD
  sandbox disabled. [V] section 1.3.
- RLBox: libraries compiled to Wasm and back for in-process isolation, chosen
  because a process per library costs memory and forces asynchronous
  interfaces. [V] URL in 4.2.

**Android.**
- Android 7.0 split `mediaserver`: a codec service holds non-secure decoders
  and software encoders; the extractor service is the least privileged and
  cannot even read file descriptors; secure decoders and hardware encoders
  stayed in `mediaserver`; all are confined by SELinux and seccomp. [V]
  https://source.android.com/docs/core/media/framework-hardening
- Later releases moved software codecs to their own `media.swcodec` process,
  updatable as a module. [I]

**macOS.** VideoToolbox decodes in a separate XPC service
(`VTDecoderXPCService`), so the parser is out of the calling process by
default. [I] (covered by the Apple report; the local note above says "and its
decoder service")

### 6.3 Options for a Wasm runtime host

| Option | Isolation of the parser | Cost | Zero-copy frames | Where it applies |
|---|---|---|---|---|
| A. In-process OS decoder that is itself out-of-process (VideoToolbox; MediaCodec, where the codec lives in a system service) | good: the OS already separated it | none | yes (IOSurface, AHardwareBuffer) | macOS, iOS, Android |
| B. In-process OS or driver decoder (Media Foundation MFTs, VA-API, Vulkan Video, V4L2) | weak: vendor driver code in the host process (VA-API, MFT) or kernel (V4L2) | none | yes | Windows, Linux |
| C. Helper process with a sandbox, frames shared by handle (dmabuf fd, DXGI shared handle, IOSurface mach port) | good | a process, IPC, per-OS sandbox profiles (seccomp, AppContainer, Seatbelt); a few ms of latency | yes, by handle passing | all desktops; what browsers do |
| D. Host-native software decoder in a memory-safe language (rav1d's Rust layer, Symphonia) | medium to good: safe Rust, but rav1d keeps dav1d's assembly | none | no (CPU frames) | all |
| E. Host-native C software decoder in-process (dav1d, FFmpeg, libopus) | none | none | no | all |
| F. Software decoder as Wasm: in the guest, or a host-loaded Wasm codec module | strong: the runtime's own sandbox | 1.7x to 3x CPU for C codecs; more for asm-dependent ones [I from 4.2] | no (CPU frames, one copy to GPU) | everywhere, including browsers |
| G. Bitstream validation in the host before submission | partial: rejects malformed headers and absurd sizes; does not protect against bugs in slice decoding | a parser per codec, which stateless APIs need anyway (section 1.1) | n/a | pairs with B and C |

### 6.4 Recommendation matrix

| Situation | Recommended | Fallback |
|---|---|---|
| macOS, iOS, Android: hardware-class codecs | A | F in the guest |
| Windows: H.264, HEVC, AAC through Media Foundation | B plus G now; C when a helper process exists | F |
| Linux desktop: VA-API or Vulkan Video | B plus G (the host-side parser is mandatory there and written in Rust), behind an embedder switch; C as the hardening step | F |
| Royalty-free software (AV1, VP9, Opus, Vorbis, FLAC, MP3) | D where a Rust decoder exists; otherwise E only behind an explicit cargo feature, or F | F |
| Headless servers, CI, edge, multi-tenant | F only; no native decoders, no hardware | none ("unsupported" result) |
| Any embedder that runs untrusted guests | the embedder must be able to turn every native decoder off, per instance, as it can today with `BIB_MEDIA_HARDWARE=0` ([V] `docs/plans/youtube-playback.md:127-130`) | |

Two points behind the matrix [I]:
- Option G is not a sandbox but it is cheap where the host already owns a Rust
  parser, and it is what lets the host reject streams whose dimensions, DPB
  size or level exceed what the guest declared, before any driver sees them.
- Option C should be designed for from the start even if it ships later: if the
  ABI never hands the guest a raw host pointer and frames are opaque handles,
  moving the decoder to another process changes nothing for guests.

---

## 7. The Rust build and dependency picture

### 7.1 How the sibling crates are shaped (the pattern to follow)

- wasmer-gui: `default = []`; features `wasix` (runtime hook), `winit` (native
  windows), `clipboard`, `pixels`, `webgpu` (integration with wasmer-webgpu),
  `js` (browser host, compiled for wasm32-unknown-unknown with wasm-bindgen),
  `cli` (standalone runner). Edition 2024, MIT, version 0.705.0, depends on
  `wasmer` 7.5 with no default features. [V] `REFS/gui/Cargo.toml`
- wasmer-webgpu: same skeleton; wgpu 29.0.4 with `metal`, `vulkan`, `dx12`;
  an alternative `dawn` feature that needs a C++ build. [V]
  `REFS/webgpu/Cargo.toml`
- wasmer-gui's default system is headless: windows that work and nobody sees,
  with a real or a manual clock (`HeadlessClock::{Real, Manual}`) and paced or
  immediate redraws; it is what the crate's tests run on and the reference for
  event ordering. [V] `REFS/gui/src/headless.rs:1-49`

### 7.2 Crates per backend

| Backend | Crates | System dependencies | Notes |
|---|---|---|---|
| Apple video | `objc2-video-toolbox` 0.3.2 (2025-10-04; Zlib OR Apache-2.0 OR MIT) [V] https://crates.io/api/v1/crates/objc2-video-toolbox ; `objc2-core-media`, `objc2-core-video`, `objc2-av-foundation` [I] | system frameworks only | wasmer-gui already depends on `objc2` 0.6 and `objc2-app-kit` 0.3 [V] `REFS/gui/Cargo.toml` |
| Windows video and audio | `windows` (0.62.2 is in the local registry [V] `CARGO/windows-0.62.2`) with the Media Foundation and Direct3D 11/12 feature sets [I] | none beyond the OS | wgpu's DX12 backend already pulls `windows` [I] |
| Linux VA-API | `cros-libva` 0.0.13, `cros-codecs` 0.0.6 [V] 1.8 | `libva.so` at run time; headers and pkg-config at build time unless loaded with `dlopen` [I] | should load lazily so the binary runs without libva |
| Linux/Windows Vulkan Video | `gpu-video` 0.5.0 (features `wgpu`, `expose-parsers`, `transcoder`) [V] 1.8; or `ash` (0.38.0+1.3.281 is in the local registry [V]) directly | Vulkan loader | H.264 decode only today |
| Linux V4L2 | `v4l2r` or raw ioctls [I] | kernel only | |
| GStreamer (optional) | `gstreamer` 0.25.4, `gstreamer-app`, `gstreamer-video` [V]/[I] | GStreamer 1.x and plugins | dynamic, LGPL |
| Android | `ndk` (media codec, AImageReader, AHardwareBuffer) [I]; cpal for AAudio [V] | NDK | |
| Audio output | `cpal` 0.18.2 (`pipewire`, `pulseaudio`, `jack`, `asio`, `audioworklet`, `custom`, `realtime`) [V] 2.2; or `cubeb` 0.38.0 [V] | ALSA headers by default on Linux; libpipewire and libpulse for those features [I] | |
| AV1 software | `rav1d` 1.1.0 (features `asm`, `bitdepth_8`, `bitdepth_16`; x86 asm needs nasm) [V] crates.io and README in 4.1; or `dav1d` 0.11.1 (links libdav1d) [V] | nasm (rav1d on x86); libdav1d or meson (dav1d) | rav1d has no Rust API yet, only dav1d's C API [V] |
| Audio software | `symphonia` 0.6.1 (per-codec features) [V]; `opus` 0.4.0 (libopus) [V] | none; libopus builds with `cc`/cmake [I] | |
| FFmpeg (optional) | `ffmpeg-next` 9.1.0 or `rsmpeg` 0.18.0 [V] 5.4 | system FFmpeg, or a long static build | the licensing features are in the crate; the choice belongs to the distributor |
| H.264 software (optional) | `openh264` 0.9.10 with `libloading` [V] | none, or Cisco's binary at run time | see 5.2 |

Binary size was not measured. Rough expectations [I]: Symphonia and libopus
add a few hundred kilobytes each; dav1d or rav1d with assembly one to three
megabytes; a minimal static FFmpeg (H.264, AAC, VP9) two to four megabytes;
the OS backends add almost nothing.

### 7.3 A feature layout that follows from the above

[I], as a proposal consistent with the sibling crates:

```
default = []
wasix      # InstantiationHook, like the siblings
js         # browser host: WebCodecs, MSE, Web Audio (wasm-bindgen)
cli        # standalone runner and test helpers
webgpu     # frames as wasmer-webgpu textures; needs the same device
gui        # present frames on a wasmer-gui window (surface-bound output)

# OS and hardware backends (target-gated; no codec code in the binary)
videotoolbox   # apple
mediafoundation# windows
vaapi          # linux; libva loaded at run time
vulkan-video   # linux, windows
v4l2           # linux
mediacodec     # android
gstreamer      # linux, optional single abstraction

# audio output
audio-cpal     # default native output
audio-cubeb    # alternative

# host-native software, royalty-free only
sw-av1         # rav1d or dav1d
sw-opus        # libopus
sw-audio       # symphonia: flac, vorbis, mp3, pcm
# host-native software with a licensing burden: never in `default`
sw-ffmpeg      # system FFmpeg, loaded at run time
sw-openh264    # Cisco binary, loaded at run time
# sandboxed software
wasm-codecs    # load codec modules as Wasm instances
```

### 7.4 The headless and test backend

What wasmer-gui's headless system does for windows, a media crate needs for
codecs and audio [I]:

- **A null audio sink with a clock.** It consumes PCM at the stream's rate
  against a real or a manual clock, reports position and a configurable
  latency, and can be told to underrun or to "change device". With the manual
  clock a test advances time and asserts exactly which frames were presented.
  cpal's `custom` host feature is one way to plug it in. [V] that the feature
  exists (2.2).
- **A deterministic fake codec.** A codec string of its own (for example
  `wmedia-test`) whose chunks are a tiny header (width, height, timestamp,
  duration, key flag, seed) and whose decoded frame is a pattern computed from
  the seed, in I420 or NV12. It exercises configure, decode, reordering (give
  it a declared reorder depth), flush, reset, drain, format change, error
  injection, and back-pressure, with no real codec and no licence. The encoder
  is the inverse. Its output hashes are stable across platforms, so the same
  test runs on the native host, the browser host and in CI.
- **Real-codec conformance, separately and opt-in.** The royalty-free software
  decoders (AV1, Opus, FLAC) can run in CI against short public vectors;
  hardware backends need the machine (as wasmer-gui splits `make test` from
  `make test-gpu` [V] `REFS/gui/README.md:240-241`).
- **The support query must be scriptable** in the headless host: a test should
  be able to say "this host has hardware H.264 and nothing else" and check the
  guest's fallback.

---

## 8. Implications for the wasmer-media design

Each item names the findings it rests on.

1. **The decoder ABI takes WebCodecs-shaped input (codec string, optional
   description record, one access unit per chunk with timestamp, duration and
   key flag) and the host converts.** Backends disagree on framing: `avcC`
   with length prefixes (VideoToolbox, local protocol), Annex B with csd
   buffers (MediaCodec, 3.1), parsed parameter structures (VA-API, Vulkan
   Video, V4L2 stateless, 1.1). The guest must never need to know which.
2. **The host owns bitstream parsers, in Rust, for H.264, HEVC, VP9 and AV1.**
   Three of the four Linux decode APIs are stateless (1.1). The same parsers
   give input validation before a driver sees the data (6.3 G) and the
   framing conversion of item 1. `cros-codecs` and `gpu-video` (feature
   `expose-parsers`) are existing starting points (1.8).
3. **Output order is presentation order, by specification.** VideoToolbox and
   the stateless APIs emit decode order, V4L2 stateful emits display order
   (1.1, `docs/plans/youtube-playback.md:123-124`). The host reorders; the
   guest sees one behaviour.
4. **Frames are opaque host handles with explicit close and a bounded number
   outstanding.** MediaCodec stalls when buffers are held (3.1); V4L2 and
   VA-API have fixed pools (1.1). The handle model is also what allows the
   decoder to move to another process later (6.3 C).
5. **Every frame describes itself:** coded and visible size, pixel format (at
   least I420, NV12, P010), colour primaries, transfer, matrix and range.
   Resolution changes arrive mid-stream and asynchronously (V4L2
   `SOURCE_CHANGE`, `onAsyncFormatChanged`); the local stack already carries
   the format per sample (`docs/plans/youtube-playback.md:146-149`).
6. **Three ways to get pixels out of a frame, chosen per frame by the guest:**
   (a) copy planes into guest memory (always available; the only option for
   software frames); (b) import as wasmer-webgpu textures without a copy;
   (c) present directly on a wasmer-gui window or layer at a given time.
   (c) is required by Android's surface-bound decoders (3.1, 3.3) and by
   hole-punch devices (1.5); (b) is where desktop performance is (the local
   21% against 46% CPU measurement, 4.2).
7. **Texture import should be specified as "N single-plane textures plus a
   conversion description", not as a YUV sampler.** wgpu has no YCbCr sampler
   conversion and its external-texture support covers only DX12 and Metal;
   wgpu 30's dmabuf import is single-plane; VA-API can export separate layers;
   Vulkan Video hands back plane views; the browser host can map the same
   shape onto `importExternalTexture` or plane copies (1.6). This needs wgpu
   30 or newer in wasmer-webgpu, which pins 29.0.4 today (1.6, 7.1).
8. **The decoder and the renderer must be able to share a GPU device.** Vulkan
   Video output is only zero-copy on the same `VkDevice` (1.6); a dmabuf
   import needs the modifier negotiated against the importing device (1.6).
   So a decoder configuration takes an optional wasmer-webgpu device handle,
   and the host may report that zero-copy is unavailable for that pairing.
9. **`isConfigSupported` returns a class, not a boolean:** `hardware`,
   `software` (host-provided), `none`; plus `zeroCopy` for the given device,
   and an instance-limit hint. The configuration carries a WebCodecs-style
   preference (`no-preference`, `prefer-hardware`, `prefer-software`) and an
   additional `require-hardware`, so a guest that bundles its own software
   codec can decline the host's (4.3). In the browser host the class is
   whatever WebCodecs reveals, which may be "unknown".
10. **Failure is normal and recoverable:** configure can fail for lack of
    instances; a running decoder can be reclaimed (Android 3.1; VideoToolbox
    session invalidation, `docs/plans/youtube-playback.md:118-120`); drivers
    are blocklisted (1.3, 1.5). The ABI needs a distinct "decoder lost, resume
    at the next key frame" error, and guests need a fallback path that the
    test backend can force (7.4).
11. **Linux backend order: VA-API, then Vulkan Video, then V4L2; GStreamer and
    system FFmpeg as optional features; NVDEC not at all** (1.8). Every one is
    loaded at run time and probed, so one binary runs on machines with none of
    them.
12. **Audio output is a host-owned ring buffer per stream with a clock
    triple.** The guest writes interleaved PCM (f32 at least; s16 optional)
    and reads `{frames_played, monotonic_time_of_that_sample, output_latency}`
    plus underrun and device-change events (2.3). No guest code runs on the
    audio thread. cpal is the default native implementation (2.2); the browser
    host is an AudioWorklet over a shared ring (cpal's own `audioworklet` host
    needs nightly Rust, so the JS host should implement it directly) (2.2).
13. **The audio clock is the master clock the API exposes; video presentation
    takes a target time on the same timeline.** PipeWire, cubeb and AAudio all
    report position and delay in a monotonic domain (2.1, 2.2, 3.2). Without
    audio, the display's refresh clock stands in, as the local player already
    does (`docs/plans/youtube-playback.md:192-197`).
14. **No royalty-bearing codec is compiled into the default host.** H.264,
    HEVC and AAC come from the OS or hardware (5.5), from an opt-in
    run-time-loaded library (system FFmpeg; Cisco's OpenH264 binary under its
    four conditions, 5.2), or from the guest. AAC has no free tier at all
    (5.1). AV1, VP9, Opus, Vorbis, FLAC and MP3 may be host-native software
    behind per-codec cargo features (5.3, 7.3).
15. **Software codecs get a sandboxed home in the design: host-loaded Wasm
    codec modules behind the same ABI.** It is the option browsers do not
    have, it keeps headless and multi-tenant hosts free of native parsers
    (6.4), it makes codecs separately distributed packages with their own
    licences (4.2), and the measured cost for H.264 is acceptable up to
    1080p60 (4.2). AV1 and VP9 at high resolution remain a hardware or
    native-software job (4.2).
16. **Embedders decide, per instance, which decoder classes are allowed:** OS
    and hardware, native software, Wasm software, or none. The default for an
    embedder that runs untrusted guests is Wasm software only (6.4). The
    support query reflects the policy, so guests need no special case.
17. **Encoders mirror decoders but are optional per backend.** Linux hardware
    encode is thinner than decode (Firefox has none; Chromium's is off by
    default; 1.5), and the royalty-free software encoders are rav1e, SVT-AV1
    and libopus (4.1). The support query must be able to say "decode yes,
    encode no" per codec.
18. **A headless backend is the default and the reference:** null audio sink
    with a manual clock, a deterministic fake codec, scriptable support
    answers and injected failures (7.4), mirroring wasmer-gui's headless
    system (7.1).
19. **MSE-style buffering stays in the guest or in a guest-side library, and
    the host ABI stays at the WebCodecs level.** WebKit's own GStreamer port
    uses the platform only to demux appends and keeps sample buffers in
    WebCore (1.5); the local engine already runs MediaSource in Wasm
    (`docs/plans/youtube-playback.md:14-15`). A host-side MSE would only make
    sense for the browser host, as a pass-through to the page's MSE.

---

## 9. Open questions

1. Does every relevant driver accept R8 and GR88 single-plane imports with the
   decoder's DRM modifier (Intel iHD, Mesa radeonsi, the NVIDIA VA-API shim)?
   Item 7 depends on it. If not, the fallback is a multi-planar import with a
   patch to wgpu-hal, or a GPU-side copy.
2. Is ANV's Vulkan Video decode still behind `ANV_DEBUG=video-decode` in the
   Mesa release distributions ship in late 2026, and which RADV hardware is on
   by default? The environment-variable page was read; the per-release feature
   list was not reachable.
3. Is VA-API decode actually active in stock Google Chrome on Linux in 2026?
   The documentation and the feature defaults disagree (1.5).
4. `cros-codecs` on crates.io is from 2025-06; is the repository's current
   state (V4L2 decoders, a C API) usable as a git dependency, and is ChromeOS
   willing to take the changes a general Linux desktop needs?
5. `gpu-video` decodes H.264 only. Who writes VP9 and AV1 Vulkan decode for a
   Rust host: upstream there, on top of `ash` in wasmer-media, or through
   FFmpeg's Vulkan hwaccel (which brings FFmpeg back as a dependency)?
6. What does a C-only dav1d or FFmpeg VP9 decoder reach under Wasmer with Wasm
   SIMD at 1080p and 1440p? Only H.264 has been measured (4.2). The answer
   decides whether Wasm codec modules are viable for YouTube's VP9/AV1 ladders
   or only for H.264 and audio.
7. Current OpenH264 capabilities: does the 2.x decoder handle Main and High
   with B-frames, and at what speed? The README still says Constrained
   Baseline (4.1).
8. Legal review, before any default is chosen: (a) whether a runtime that
   merely calls OS decoders needs any pool licence; (b) whether the under-
   100,000-unit AVC and HEVC tiers require a signed licence; (c) AAC-LC patent
   status and whether Symphonia's or FFmpeg's AAC decoder can be enabled by
   default in any distribution channel; (d) whether distributing a Wasm codec
   module through a package registry makes the registry operator a codec
   distributor.
9. Helper-process decoding (6.3 C): can Wasmer's embedding model accommodate a
   sandboxed child process on all three desktops, and how are frames passed to
   a wgpu device in the parent (dmabuf fd, DXGI shared handle, IOSurface)? The
   Apple and Windows reports should confirm the handle types.
10. cpal versus cubeb for latency reporting: does cpal's PipeWire host expose
    `pw_time`-quality delay, and does its callback timestamp include the
    device latency on every host? Not verified here.
11. DRM-protected content (Widevine, PlayReady, FairPlay; Android secure
    codecs with surface-only output) is out of scope here, but item 6(c),
    surface-bound output, is the hook it would need. Is that a goal?
12. HDR: P010 frames and BT.2020/PQ metadata can be described (item 5), but
    wasmer-webgpu's native surfaces present in sRGB with standard tone mapping
    ([V] `REFS/webgpu/README.md:234-236`). Is HDR output in scope for the
    first version?
