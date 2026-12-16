# Windows as a wasmer-media backend: Media Foundation, DXVA / D3D11 / D3D12 video, WASAPI

Research date: 2026-11-11. Scope: what the native Rust host of wasmer-media
should use on Windows for decode, encode, GPU hand-off and audio output, and
what that implies for the guest ABI.

## 0. Method and source keys

Every substantive claim is tagged **[V]** (read in a primary source on
2026-11-11; the source is named right there) or **[I]** (inferred or from
memory; not checked). Line numbers refer to the default branch as fetched on
2026-11-11 and will drift.

| Key | Source |
|---|---|
| MSL | `https://learn.microsoft.com/en-us/windows/win32/` + path (read as the Markdown source in `github.com/MicrosoftDocs/win32` and `MicrosoftDocs/sdk-api`) |
| CR | `https://github.com/chromium/chromium/blob/main/` + path |
| FF | `https://github.com/mozilla-firefox/firefox/blob/main/` + path |
| FFM | `https://github.com/FFmpeg/FFmpeg/blob/master/` + path |
| GST | `https://github.com/GStreamer/gstreamer/blob/main/subprojects/gst-plugins-bad/` + path |
| WGPU | `https://github.com/gfx-rs/wgpu/blob/trunk/` + path |
| DAWN | `https://github.com/google/dawn/blob/main/` + path |
| WK | `third_party/WebKit/` + path (checkout `aec9d2ad`, 2026-06-07) |
| REF | `$SCRATCH/refs/` + path |

## 1. Summary

1. Windows offers four decode entry points. Only two fit a WebCodecs-shaped
   ABI: **decoder MFTs driven by hand** (what Firefox does) and **direct DXVA
   through `ID3D11VideoDecoder` / `ID3D12VideoDecoder` with our own bitstream
   parser** (what Chromium does). `IMFSourceReader` and `IMFMediaEngine` own
   the demuxer, the clock and the renderer; they match `<video src>`, not
   `VideoDecoder.decode()`.
2. The MFT route is small and gets a software fallback for H.264 for free, but
   HEVC and AV1 exist only when a Store codec pack is installed, AV1 and VP9
   MFTs are hardware-only, AC-3 left the OS in Windows 11 24H2, and N editions
   have no Media Foundation at all until the user installs the Media Feature
   Pack.
3. The direct-DXVA route depends only on the GPU driver's profile list, not on
   codec packs, and gives full control of the output textures. It costs a
   parser and DPB manager per codec (H.264, HEVC, VP9, AV1).
4. Decoded frames are NV12 / P010 D3D11 textures, usually **one texture array
   with one slice per picture**. Arrays cannot be shared across devices. A
   frame reaches another device (wgpu's D3D12 device) only as a single
   texture created with `D3D11_RESOURCE_MISC_SHARED_NTHANDLE`, so the realistic
   plan is: decode, then one GPU-side copy (`VideoProcessorBlt` or
   `CopySubresourceRegion`) into a shareable texture, unless the driver
   accepts single-texture decode.
5. wgpu 29 (what wasmer-webgpu pins) can wrap an `ID3D12Resource`
   (`wgpu_hal::dx12::Device::texture_from_raw`) and has NV12 / P010 formats on
   DX12; `with_plane_slice` (wgpu 30) and Vulkan
   `texture_from_d3d11_shared_handle` exist too. Dawn has
   `SharedTextureMemoryDXGISharedHandle` with fences. Both require array
   size 1.
6. The lowest-power path is not WebGPU at all: a DirectComposition visual fed
   by a YUV or decode swap chain, which DWM can promote to a hardware overlay
   plane. Chromium does this for every eligible video. It needs a "video
   layer" concept in the ABI, owned by the host.
7. Audio output is WASAPI shared mode, event driven, with `IAudioClock` as the
   master clock. cpal already does this in Rust; cubeb is the reference for
   device-change handling and `IAudioClient3` low latency.
8. Encode: hardware encoder MFTs are asynchronous MFTs configured through
   `ICodecAPI`; the property set maps cleanly onto WebCodecs
   `VideoEncoderConfig`. Chromium also ships a D3D12 encode path.
9. Protected content is only reachable through `IMFMediaEngine` plus a Media
   Foundation CDM (PlayReady SL3000), rendered through a DirectComposition
   surface handle; frames are never visible to the application. Out of scope
   for v0, but it constrains the shape of a future "playback" object.
10. WebKit's own Windows port is not a usable base: Media Session + EVR +
    Direct3D 9, a CPU read-back per painted frame, no MSE, no Web Audio.

## 2. What WebKit's Windows port does today

- The Win port sets `USE_MEDIA_FOUNDATION` from `ENABLE_VIDEO` and does not
  use GStreamer. [V] `WK/Source/cmake/OptionsWin.cmake:132`; no `GSTREAMER`
  option in that file.
- `ENABLE_MEDIA_SOURCE` is OFF, `ENABLE_WEB_AUDIO` is OFF,
  `ENABLE_LEGACY_ENCRYPTED_MEDIA` is OFF. [V] `WK/Source/cmake/OptionsWin.cmake:77,87,100`.
  There is no `platform/audio/win` directory. [V] directory listing.
- The only engine is `MediaPlayerPrivateMediaFoundation` (3,021 lines). It
  builds an `IMFMediaSession` topology from `MFCreateSourceResolver`, with
  `MFCreateAudioRendererActivate` (SAR) and `MFCreateVideoRendererActivate`
  (EVR) outputs, and a custom EVR presenter on **Direct3D 9Ex**
  (`Direct3DCreate9Ex`, `DXVA2CreateDirect3DDeviceManager9`). [V]
  `WK/Source/WebCore/platform/graphics/win/MediaPlayerPrivateMediaFoundation.cpp:533-536,579,752-757,2887-2891`.
  Link libraries: `d3d9 dxva2 evr mf mfplat mfuuid strmiids`. [V]
  `WK/Source/WebCore/PlatformWin.cmake:179-188`.
- Painting copies the D3D9 surface to a system-memory surface, `LockRect`s it
  and draws it as a native image. [V] same file, `paintCurrentFrame`,
  lines 2819-2880 (`LockRect` at +30, `drawNativeImage` at +58).
- `supportsType` only checks the container MIME type against a cache. [V]
  same file, lines 210-219.

Conclusion: URL playback only, D3D9-era, CPU read-back. Nothing to reuse for
MSE, WebCodecs, Web Audio or zero-copy. [I]

## 3. Decode options

### 3.1 Comparison

| | (a) Decoder MFT by hand | (b) Direct DXVA (D3D11 / D3D12 video) | (c) `IMFSourceReader` | (d) `IMFMediaEngine` |
|---|---|---|---|---|
| Input | one access unit per `IMFSample` | parsed picture params + slice data per frame | URL or `IMFByteStream` (container) | URL, byte stream, or MSE source buffers |
| Who parses the bitstream | the MFT (system DLL, in our process) | us | MF source + MFT | MF |
| Who owns the clock / A-V sync | us | us | us (pull model) | MF |
| Output | `IMFSample` with `IMFDXGIBuffer` (texture + subresource) or system memory | our own `ID3D11Texture2D` / `ID3D12Resource` | same as (a) | swap chain / DComp surface, or `TransferVideoFrame` copy |
| Software fallback | H.264, HEVC (with pack): yes. VP9, AV1: no | none (we bring FFmpeg / dav1d in the guest) | as (a) | as (a) |
| Depends on codec packs | yes (HEVC, AV1) | no, only on the driver | yes | yes |
| Fits WebCodecs `VideoDecoder` | yes | yes | no | no |
| Fits MSE in the guest (WebCore parses fMP4) | yes | yes | no | only by giving MSE to MF |
| DRM | no | no (Chromium rejects encrypted configs) | no | yes (PlayReady) |
| Used by | Firefox, GStreamer `mf*` (encode + audio), FFmpeg `*_mf` (encode) | Chromium, GStreamer `d3d11*dec` / `d3d12*dec`, FFmpeg `d3d11va` / `d3d12va` | simple apps | Chromium `MediaFoundationRenderer` (protected content), Firefox MF media engine |

### 3.2 (a) Decoder MFTs

**Creation and enumeration.**
- H.264: `CoCreateInstance(CLSID_CMSH264DecoderMFT)` (declared in
  `wmcodecdsp.h`; note the name is `CMSH264`, not `MSH264`), or
  `MFTEnumEx`. DLL `msmpeg2vdec.dll`. Baseline / Main / High up to level 5.1,
  4:2:0 or monochrome, 48x48 to 4096x2304; DXVA guaranteed only to 1920x1088.
  [V] MSL `medfound/h-264-video-decoder`.
- Input **must be Annex B with start codes**; the decoder skips bytes until
  it sees SPS and PPS. [V] same page. So an `avcC` description plus
  length-prefixed samples (what WebCodecs and Nauta's `/bib-media/h264`
  device carry, `tools/wasix/browser-page/native-media.rs:14-15`) must be
  converted by the host. [I]
- Output subtypes for H.264: I420, IYUV, NV12, YUY2, YV12. [V] same page.
- HEVC: Main, Main Still Picture, Main10; output NV12 and P010; max
  4096x2304; minimum client Windows 10. [V] MSL `medfound/h-265---hevc-video-decoder`.
  Firefox creates it with `MFTEnumEx(MFT_CATEGORY_VIDEO_DECODER,
  MFVideoFormat_HEVC -> NV12)`. [V] `FF/dom/media/platforms/wmf/WMFDecoderModule.cpp:254-259`.
- VP8 / VP9: `CLSID_CMSVPXDecMFT`; Firefox requires DXVA for it, requires
  build 16287 for VP8, and wraps creation in a crash guard. [V]
  `FF/dom/media/platforms/wmf/WMFDecoderModule.cpp:207-238`.
- AV1: enumerated by type (`MFVideoFormat_AV1 -> NV12`); "AV1 MFT requires
  DXVA". [V] `FF/dom/media/platforms/wmf/WMFDecoderModule.cpp:240-253`.
- `MFTEnumEx` flags: `SYNCMFT`, `ASYNCMFT`, `HARDWARE`, `FIELDOFUSE`,
  `LOCALMFT`, `TRANSCODE_ONLY`, `SORTANDFILTER`. [V] MSL
  `api/mfapi/nf-mfapi-mftenumex`. `MFTEnum` never returns async MFTs. [V]
  MSL `medfound/asynchronous-mfts`.

**Availability by SKU** (version-sensitive).

| Codec | In-box on Windows 10 / 11 desktop | Notes |
|---|---|---|
| H.264 decode + encode | yes | [V] MSL `medfound/supported-media-formats-in-media-foundation` (Windows 7+) |
| HEVC | **no**, optional codec pack | [V] `learn.microsoft.com/en-us/windows/apps/develop/media-authoring-processing/supported-codecs` (ms.date 2026-05-12): "H.265 and AV1 are available with the install of the corresponding optional codec pack"; "not necessarily supported by all devices". Paid "HEVC Video Extensions" vs the free OEM-preinstalled "from Device Manufacturer" package: [I] |
| VP8 / VP9 | listed without a footnote | [V] same page. Whether every SKU has the VP9 package preinstalled: [I] |
| AV1 | **no**, optional codec pack; hardware only | [V] same page; hardware-only per Firefox comment above |
| AAC (LC, HE v1/v2) decode, AAC-LC encode | yes | [V] same page |
| MP3 decode/encode, FLAC decode/encode, ALAC decode/encode | yes | [V] same page |
| Opus | subtype `MFAudioFormat_Opus` "Supported in Windows 10 and later"; **not in the supported-codecs table** | [V] MSL `medfound/audio-subtype-guids`; decoder presence must be probed at run time [I] |
| Vorbis | no subtype listed | [V] absent from MSL `medfound/audio-subtype-guids`; Web Media Extensions package: [I] |
| AC-3 | in-box before Windows 11 24H2; **removed from 24H2 on** ("many device manufacturers will pre-install") | [V] supported-codecs page |
| Everything (N / KN editions) | **absent** until the Media Feature Pack optional feature is installed | [V] `MFStartup` returns `E_NOTIMPL` when "the media components are not present" (MSL `api/mfapi/nf-mfapi-mfstartup`, KB2703761); [V] N editions exclude "media-related technologies", pack installed from Settings > Optional features (`support.microsoft.com/.../media-feature-pack-list-for-windows-n-editions-c1c6fffa-...`). The pack page does not say whether Store codec packs must be added afterwards; a Firefox bug reports they must. [I] |

Chromium loads `mf.dll` and `mfplat.dll` explicitly and treats failure as
"no Media Foundation". [V] `CR/media/base/win/mf_initializer.cc:41-45`.
Firefox records AV1 / HEVC as "lack of extension" and reports
`UnsureDueToLackOfExtension`. [V] `FF/dom/media/platforms/wmf/WMFDecoderModule.cpp:138-151,379-380`.

**Processing model (synchronous MFT).**
- `ProcessInput` until it refuses, then `ProcessOutput`;
  `MF_E_TRANSFORM_NEED_MORE_INPUT` means feed more. [V] MSL
  `medfound/asynchronous-mfts` ("About"), `api/mftransform/nf-mftransform-imftransform-processoutput`.
- If the input type carries only major type and subtype, the H.264 decoder
  offers a placeholder output type and signals the real one with
  `MF_E_TRANSFORM_STREAM_CHANGE` from `ProcessOutput`; the client then calls
  `GetOutputAvailableType` + `SetOutputType` and continues. [V] MSL
  `medfound/h-264-video-decoder`, `medfound/handling-stream-changes`. The
  same happens on a mid-stream resolution change. Firefox loops on it with a
  cap of 100 type changes. [V] `FF/dom/media/platforms/wmf/WMFVideoMFTManager.cpp:841-928`.
- Whether the client must drain before a new **input** type depends on
  `MFT_SUPPORT_DYNAMIC_FORMAT_CHANGE`. [V] MSL `medfound/handling-stream-changes`.
- Flush = `MFT_MESSAGE_COMMAND_FLUSH`; drain = `MFT_MESSAGE_COMMAND_DRAIN`
  then `ProcessOutput` until `NEED_MORE_INPUT`. [V] same pages.
- With `MFT_OUTPUT_STREAM_PROVIDES_SAMPLES` the MFT allocates output samples
  (always the case with D3D11 output). [V] MSL
  `medfound/supporting-direct3d-11-video-decoding-in-media-foundation`.
- Frame reordering: the MFT outputs in presentation order with the input
  sample's timestamp carried through; with B-frames it holds frames back.
  [I] `CODECAPI_AVLowLatencyMode` removes that delay: "one input sample shall
  produce one output sample" (written for encoders; applies to both). Type
  quirk: the H.264 decoder takes it as `VT_UI4`, everything else `VT_BOOL`.
  Windows 8+. [V] MSL `medfound/codecapi-avlowlatencymode`. Firefox sets it
  through the attribute store when the stream or a pref asks for low latency,
  and treats failure as non-fatal. [V] `FF/dom/media/platforms/wmf/WMFVideoMFTManager.cpp:250-257`.
- Other useful decoder attributes: `CODECAPI_AVDecNumWorkerThreads`,
  `CODECAPI_AVDecVideoMaxCodedWidth/Height`,
  `CODECAPI_AVDecVideoAcceleration_H264`,
  `MF_SA_MINIMUM_OUTPUT_SAMPLE_COUNT`. [V] MSL `medfound/h-264-video-decoder`.

**Asynchronous MFTs** (all hardware MFTs, so every hardware encoder and some
decoders).
- Hardware MFTs "must use the new asynchronous processing model". [V] MSL
  `medfound/hardware-mfts`.
- Must be unlocked with `MF_TRANSFORM_ASYNC_UNLOCK = TRUE`, otherwise most
  methods return `MF_E_TRANSFORM_ASYNC_LOCKED`. [V] MSL `medfound/asynchronous-mfts`.
- Event driven through `IMFMediaEventGenerator`: `METransformNeedInput` (one
  `ProcessInput` allowed per event, else `MF_E_NOTACCEPTING`),
  `METransformHaveOutput` (one `ProcessOutput` per event, else
  `E_UNEXPECTED`), `METransformDrainComplete`, `METransformMarker`. Never
  returns `NEED_MORE_INPUT`. After flush or drain no `NeedInput` arrives until
  `MFT_MESSAGE_NOTIFY_START_OF_STREAM`. Must implement `IMFShutdown`. [V] same page.

**Hardware decode through the MFT.**
- The pipeline (us) creates the D3D11 device and an `IMFDXGIDeviceManager`
  (`MFCreateDXGIDeviceManager` + `ResetDevice`), checks `MF_SA_D3D11_AWARE`,
  and sends `MFT_MESSAGE_SET_D3D_MANAGER`. The MFT calls `OpenDeviceHandle`,
  `GetVideoService(IID_ID3D11VideoDevice)`. Multithread protection
  (`ID3D10Multithread::SetMultithreadProtected(TRUE)`) is recommended to
  avoid deadlocks. If no decoder configuration exists the MFT returns
  `MF_E_UNSUPPORTED_D3D_TYPE` and the pipeline resets the manager to NULL to
  fall back to software. [V] MSL
  `medfound/supporting-direct3d-11-video-decoding-in-media-foundation`.
- Output allocation, as documented for MFT authors: one `ID3D11Texture2D`
  **texture array**, `ArraySize` = references + deinterlace (3) + buffering,
  `BindFlags = D3D11_BIND_DECODER | MF_SA_D3D11_BINDFLAGS`; one
  `MFCreateDXGISurfaceBuffer(texture, index)` per slice. [V] same page.
  The consumer reads `IMFDXGIBuffer::GetResource` +
  `GetSubresourceIndex`. [V] `FF/dom/media/platforms/wmf/DXVA2Manager.cpp:832-842`.
- Hints the client may set on the output stream attributes:
  `MF_SA_D3D11_BINDFLAGS` (a hint; the MFT may ignore it),
  `MF_SA_D3D11_USAGE`, `MF_SA_D3D11_SHARED` ("shareable using keyed-mutex"),
  `MF_SA_D3D11_SHARED_WITHOUT_MUTEX` ("shareable using the legacy
  mechanism"). The last two are documented for the **video sample
  allocator**, not for decoders. [V] MSL `medfound/mf-sa-d3d11-bindflags`,
  `mf-sa-d3d11-shared`, `mf-sa-d3d11-shared-without-mutex`.
- Firefox nevertheless sets `MF_SA_D3D11_SHARED_WITHOUT_MUTEX = TRUE` and
  `MF_SA_D3D11_BINDFLAGS = SHADER_RESOURCE | DECODER` on the decoder's output
  stream for its zero-copy NV12 mode, plus
  `MF_SA_MINIMUM_OUTPUT_SAMPLE_COUNT(_PROGRESSIVE) = 11` so the array is
  large enough for frames held by the compositor. Zero-copy is NV12 8-bit SDR
  only (P010 not implemented, bug 2008886), only when the decoder device is
  the compositor device, and is disabled when more than 14 frames are
  outstanding. [V] `FF/dom/media/platforms/wmf/WMFVideoMFTManager.cpp:260-277,437-443`,
  `FF/dom/media/platforms/wmf/DXVA2Manager.cpp:376-395`.
- Otherwise Firefox copies each frame: `CopySubresourceRegion` from the
  decoder slice into a shareable texture (comment: "Our video frame is stored
  in a non-sharable ID3D11Texture2D. We need to create a copy of that frame as
  a sharable resource"), or `VideoProcessorBlt` to BGRA when NV12 is blocked.
  [V] `FF/dom/media/platforms/wmf/DXVA2Manager.cpp:1339-1362`.
- Media Foundation with a **D3D12** device: `mfd3d12.h` exists
  (`IMFD3D12SynchronizationObject`, `IMFD3D12SynchronizationObjectCommands`,
  `MFCreateD3D12SynchronizationObject`) for synchronizing producer / consumer
  access. [V] MSL `api/mfd3d12/`. How a decoder MFT is put on a D3D12 device
  (device manager with `ID3D12Device`, attribute names, minimum build) is not
  described in the pages read. [I] Windows 11 only.

**Process placement in Firefox.** DXVA decoding is allowed only in the RDD or
GPU process; the GPU process refuses the software H.264 MFT; the utility
process is audio only. [V] `FF/dom/media/platforms/wmf/WMFVideoMFTManager.cpp:136-138`,
`FF/dom/media/platforms/wmf/WMFDecoderModule.cpp:184-205`.

### 3.3 (b) Direct DXVA: what Chromium does

- One decoder class, `D3DVideoDecoder`, over a D3D11 or D3D12 backend, with
  Chromium's own cross-platform bitstream decoders: `H264Decoder`,
  `H265Decoder`, `VP9Decoder`, `AV1Decoder` (parsing, DPB, reordering). [V]
  `CR/media/gpu/windows/d3d_video_decoder.cc:185-203`. No MFT is involved.
- Capability detection is the driver's profile list only:
  `ID3D11VideoDevice::GetVideoDecoderProfileCount/Profile` +
  `CheckVideoDecoderFormat`, or `D3D12_FEATURE_VIDEO_DECODE_PROFILES` /
  `_SUPPORT`; maximum resolution is found by probing. [V]
  `CR/media/gpu/windows/supported_profile_helpers.cc:55-58,105-130,227-252`.
  So HEVC and AV1 hardware decode work without Store codec packs. [I]
  (follows from the code; not tested on a clean install).
- Why Chromium does it this way (no single design doc found): [I] control
  over output textures (bind flags, sharing, array vs single), identical
  behaviour and error handling across platforms, no dependency on codec
  packs, no vendor MFT bugs, and its own software decoders as fallback.
- Per-frame D3D11 flow: `DecoderBeginFrame(output view)`,
  `GetDecoderBuffer` / fill / `ReleaseDecoderBuffer` for picture parameters,
  quant matrices, slice control and bitstream, `SubmitDecoderBuffers`,
  `DecoderEndFrame`; D3D11 uses the DXVA 2 structures. [V] MSL
  `medfound/supporting-direct3d-11-video-decoding-in-media-foundation`.
- Output texture: `Usage = DEFAULT`, `BindFlags = D3D11_BIND_DECODER |
  D3D11_BIND_SHADER_RESOURCE`, `MipLevels = 1`. [V]
  `CR/media/gpu/windows/d3d_decoder_configurator.cc:219-229`.
- **Array or single texture is the driver's choice**: bit 14 of
  `D3D11_VIDEO_DECODER_CONFIG::ConfigDecoderSpecific` set means an array of
  single textures, clear means one texture with array slices. [V]
  `CR/media/gpu/windows/d3d11_video_decoder_wrapper.cc:53-79`. A workaround
  `disable_decode_into_array_texture` exists. [V]
  `CR/media/gpu/windows/d3d_video_decoder.cc:284-286`.
- Sharing: with the D3D12 decoder, or when `kD3D11VideoDecoderUseSharedHandle`
  (enabled by default) and the driver recommends single textures, output
  textures get `D3D11_RESOURCE_MISC_SHARED_NTHANDLE | D3D11_RESOURCE_MISC_SHARED`
  (no keyed mutex). Otherwise `MiscFlags = 0` when a decode swap chain is
  possible ("Decode swap chains do not support shared resources",
  crbug 911847), else `D3D11_RESOURCE_MISC_SHARED`. [V]
  `CR/media/gpu/windows/d3d_video_decoder.cc:143-146,276-286`,
  `CR/media/gpu/windows/d3d_decoder_configurator.cc:173-192`,
  `CR/media/base/media_switches.cc:496-497`.
  A TODO says array textures with shared handles wait on Dawn support
  (crbug dawn/1932). [V] `CR/media/gpu/windows/d3d11_video_decoder_wrapper.cc:76-77`.
- Picture buffer count = what the codec needs + 1 "for overlay weirdness". [V]
  `CR/media/gpu/windows/d3d_video_decoder.cc:779-784`.
- Output formats: NV12 for 8-bit, P010 for 10-bit; 4:2:2 / 4:4:4 decoder
  outputs (YUY2, AYUV, Y210, Y410, Y416) are converted. When the wanted
  output differs from the decoder format, or the workaround
  `disable_dxgi_zero_copy_video` is set, a `CopyTextureSelector` allocates a
  second texture (`ArraySize 1`, `SHADER_RESOURCE | RENDER_TARGET`, optional
  NT handle) and each frame goes through `ID3D11VideoContext::VideoProcessorBlt`
  under a keyed-mutex acquire. [V]
  `CR/media/gpu/windows/d3d11_texture_selector.cc:38,69-200,246-265`,
  `CR/media/gpu/windows/d3d11_copying_texture_wrapper.cc:83-131`.
- Encrypted configs are rejected (`kUnsupportedEncryptionMode`). [V]
  `CR/media/gpu/windows/d3d_video_decoder.cc:355-357`.
- **D3D12 decode** exists and is off by default (`kD3D12VideoDecoder`,
  `FEATURE_DISABLED_BY_DEFAULT`). [V] `CR/media/base/media_switches.cc:1571-1572`.
  It uses `ID3D12VideoDevice::CreateVideoDecoder` + `CreateVideoDecoderHeap`
  and `ID3D12VideoDecodeCommandList::DecodeFrame` with explicit reference
  frames. [V] `CR/media/gpu/windows/d3d12_video_decoder_wrapper.cc:211,425-452`.
  D3D12 design points: no decoder re-creation on resolution change (only the
  heap), the app manages all reference frames, texture arrays or arrays of
  textures both allowed, a fence per output buffer. [V] MSL
  `medfound/direct3d-12-video-overview`. Some drivers require
  reference-only allocations
  (`D3D12_VIDEO_DECODE_CONFIGURATION_FLAG_REFERENCE_ONLY_ALLOCATIONS_REQUIRED`),
  i.e. the DPB cannot be sampled and a separate output is mandatory. [V]
  `FFM/libavcodec/d3d12va_decode.c:98,376`.
- Others on this route: GStreamer registers `d3d11{h264,h265,vp9,vp8,av1,mpeg2}dec`
  at `GST_RANK_PRIMARY` or `+1` and D3D12 decoders at `PRIMARY + 2` when
  enabled; its Media Foundation plugin provides only encoders (H.264, H.265,
  VP9), AAC / MP3 encode and decode, and capture. [V]
  `GST/sys/d3d11/plugin.cpp:198-208`, `GST/sys/d3d12/plugin.cpp:105,153-190`,
  `GST/sys/mediafoundation/plugin.cpp:231-245`. FFmpeg: `d3d11va` hwaccel
  with a frame pool that is a texture array of `initial_pool_size` unless the
  caller supplies textures, `D3D11_CREATE_DEVICE_VIDEO_SUPPORT`, multithread
  protection, optional `SHARED` flag; `d3d12va` similarly. [V]
  `FFM/libavutil/hwcontext_d3d11va.c:234,304,625,688,725-726`,
  `FFM/libavutil/hwcontext_d3d12va.c:287-333,801-802`.

### 3.4 (c) `IMFSourceReader`

- Wraps a media source and, on request, loads the decoder and manages the
  data flow; can do limited video processing. Pull model (`ReadSample`),
  optionally asynchronous. [V] MSL `medfound/source-reader`.
- `MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS` lets it use hardware MFTs;
  `MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING` adds colour conversion,
  deinterlace, resize, frame-rate conversion. [V] MSL
  `medfound/mf-readwrite-enable-hardware-transforms`,
  `medfound/mf-source-reader-enable-advanced-video-processing`.
  `MF_SOURCE_READER_D3D_MANAGER` for DXVA. [I]
- Input is a container. To feed it elementary-stream chunks we would have to
  implement a custom `IMFMediaSource`. For an ABI whose guest already demuxes
  (WebCore's MSE, or a WebCodecs user) it adds a layer and removes control
  (flush, reconfigure, per-frame timing). Useful only for a possible
  host-side "decode this file / URL" convenience. [I]

### 3.5 (d) `IMFMediaEngine`

- An HTML5-`<video>`-shaped object. Created through
  `IMFMediaEngineClassFactory` with attributes `MF_MEDIA_ENGINE_CALLBACK`,
  `MF_MEDIA_ENGINE_DXGI_MANAGER` ("In frame-server mode, this attribute
  enables the Media Engine to use hardware acceleration for video decoding
  and video processing"), `MF_MEDIA_ENGINE_EXTENSION`,
  `MF_MEDIA_ENGINE_CONTENT_PROTECTION_FLAGS`, `MF_MEDIA_ENGINE_OPM_HWND`,
  `MF_MEDIA_ENGINE_AUDIO_CATEGORY`; flags `MF_MEDIA_ENGINE_AUDIOONLY`,
  `MF_MEDIA_ENGINE_REAL_TIME_MODE`. [V] MSL
  `medfound/mf-media-engine-dxgi-manager`;
  `CR/media/renderers/win/media_foundation_renderer.cc:754-796`.
- Two output modes: **frame-server** (`TransferVideoFrame` "copies the
  current video frame to a DXGI surface or WIC bitmap"; protected content
  needs `IMFMediaEngineProtectedContent::TransferVideoFrame`) and
  **windowless swap chain** (`IMFMediaEngineEx::EnableWindowlessSwapchainMode`
  + `GetVideoSwapchainHandle`, a DirectComposition surface handle). [V] MSL
  `api/mfmediaengine/nf-mfmediaengine-imfmediaengine-transfervideoframe`;
  `CR/media/renderers/win/media_foundation_renderer.cc:1334-1346`.
- MSE: `IMFMediaSourceExtension` and `IMFSourceBuffer` implement the W3C MSE
  object model inside MF (Windows 8.1+, desktop apps). [V] MSL
  `api/mfmediaengine/nn-mfmediaengine-imfmediasourceextension`. Method list
  (`AddSourceBuffer`, `SetDuration`, `SetEndOfStream`, `IsTypeSupported`;
  `Append`, `Remove`, `GetBuffered`, `SetTimeStampOffset`): [I].
- Chromium does **not** use that MSE implementation. It keeps its own demuxer
  and feeds the engine through a custom `IMFMediaSource`
  (`MediaFoundationSourceWrapper`, `MediaFoundationStreamWrapper`) registered
  via `MF_MEDIA_ENGINE_EXTENSION`. [V] directory listing of
  `CR/media/renderers/win/`; `media_foundation_renderer.cc:783`.
- Chromium uses the engine for encrypted playback by default; clear playback
  through it is behind `kMediaFoundationClearPlayback` (disabled by default).
  Encrypted playback requires Windows 10 20H1+, x86-64, not emulated on
  ARM64. [V] `CR/media/base/win/mf_feature_checks.cc:19-40`,
  `CR/media/base/media_switches.cc:1615`.

## 4. Encode

- In-box software H.264 encoder MFT: Baseline, Main, High (High needs
  Windows 8); input I420 / IYUV / NV12 / YUY2 / YV12. In-box HEVC encoder:
  Main profile, NV12 input, Windows 10. [V] MSL `medfound/h-264-video-encoder`,
  `medfound/h-265---hevc-video-encoder`.
- Hardware encoders (Intel Quick Sync, NVIDIA NVENC, AMD AMF) are vendor
  async MFTs found with `MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER,
  MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER, NV12 -> codec)`;
  the activation object carries `MFT_ENUM_ADAPTER_LUID` to match the GPU.
  [V] `CR/media/gpu/windows/mf_video_encoder_util.cc:231,271`,
  `CR/media/gpu/windows/media_foundation_video_encode_accelerator_win.cc:519`.
  They accept D3D11 NV12 textures after `MFT_MESSAGE_SET_D3D_MANAGER`. [V]
  same file, line 708; `FFM/libavcodec/mfenc.c:351,493`.
- FFmpeg exposes `h264_mf`, `hevc_mf`, `av1_mf` (and `aac_mf`, `ac3_mf`,
  `mp3_mf`) with pixel formats NV12, YUV420P, D3D11. [V]
  `FFM/libavcodec/mfenc.c:1484-1486,1522,1531-1533`.
- Chromium also has `D3D12VideoEncodeAccelerator` (H.264, HEVC, AV1), enabled
  by default. [V] `CR/media/base/media_switches.cc:1577`,
  `CR/media/gpu/windows/d3d12_video_encode_accelerator.cc:484-492`.

**`ICodecAPI` to WebCodecs `VideoEncoderConfig` / `encode()` options.**

| WebCodecs | Media Foundation | Evidence |
|---|---|---|
| `codec` (profile, level) | output type `MF_MT_SUBTYPE`, `MF_MT_MPEG2_PROFILE` (`eAVEncH264VProfile_*`), `MF_MT_MPEG2_LEVEL`; HEVC `MF_MT_VIDEO_PROFILE` | [V] MSL encoder pages |
| `width`, `height`, `framerate` | `MF_MT_FRAME_SIZE`, `MF_MT_FRAME_RATE` on both types | [V] MSL encoder pages |
| `bitrate` | `CODECAPI_AVEncCommonMeanBitRate` (changeable while running) | [V] `CR/.../media_foundation_video_encode_accelerator_win.cc:1118-1133,1833-1834` |
| `bitrateMode: "constant"` | `CODECAPI_AVEncCommonRateControlMode = eAVEncCommonRateControlMode_CBR` | [V] same file, 1765-1790 |
| `bitrateMode: "variable"` | `..._PeakConstrainedVBR` + `CODECAPI_AVEncCommonMaxBitRate` | [V] same |
| `bitrateMode: "quantizer"`, per-frame QP | `..._Quality` + `CODECAPI_AVEncVideoEncodeQP` per frame | [V] same file, 2042-2043 |
| `latencyMode: "realtime"` | `CODECAPI_AVLowLatencyMode = TRUE`; `CODECAPI_AVEncMPVDefaultBPictureCount = 0` | [V] same file, 1862-1866, 1898 |
| `scalabilityMode: "L1T2" / "L1T3"` | `CODECAPI_AVEncVideoTemporalLayerCount`; per-frame `CODECAPI_AVEncVideoSelectLayer`; vendor quirks around `CODECAPI_AVEncVideoMaxNumRefFrame` | [V] same file, 1799-1819, 2037-2038 |
| `encode(frame, { keyFrame: true })` | `CODECAPI_AVEncVideoForceKeyFrame = 1` before the input | [V] same file, 2053-2055; `FFM/libavcodec/mfenc.c:679` |
| GOP length (not in WebCodecs; a host default) | `CODECAPI_AVEncMPVGOPSize` | [V] same file, 1858-1859 |
| `contentHint` (screen) | `CODECAPI_AVScenarioInfo`, `CODECAPI_AVEncVideoContentType` | [V] same file, 1877-1893; MSL `medfound/h-264-video-encoder` |
| `hardwareAcceleration` | `MFT_ENUM_FLAG_HARDWARE` vs `SYNCMFT` | [V] `GST/sys/mediafoundation/gstmfvideoencoder.cpp:1959,2012` |
| `avc.format: "avc" / "annexb"` | MFT output is Annex B; `avcC` must be built from `MF_MT_MPEG_SEQUENCE_HEADER` | [I] |
| Resolution change without re-init | `CODECAPI_AVEncAdaptiveMode = eAVEncAdaptiveMode_Resolution` if modifiable | [V] same Chromium file, 1850-1853 |

Every property must be probed with `ICodecAPI::IsModifiable` / `IsSupported`
first; Chromium branches on GPU vendor in several places. [V] same file,
1790-1900.

## 5. Audio decode and encode

- AAC decoder `CLSID_CMSAACDecMFT`: AAC-LC (multichannel), HE-AAC v1
  (multichannel), HE-AAC v2 (stereo). Input raw AAC or ADTS, LATM/LOAS from
  Windows 8, selected by `MF_MT_AAC_PAYLOAD_TYPE`; `MF_MT_USER_DATA` carries
  the `HEAACWAVEINFO` tail + AudioSpecificConfig. Output 16-bit PCM or float.
  **Sample rates above 48 kHz are not supported.** [V] MSL `medfound/aac-decoder`.
  HE-AAC can come out with twice the configured rate and channel count;
  Chromium accepts that and reconfigures on the first frame. [V]
  `CR/media/filters/win/media_foundation_audio_decoder.cc:60-67`.
- MP3 decoder `CLSID_CMP3DecMediaObject` (MPEG-1 and MPEG-2 Layer 3). [V] MSL
  `medfound/windows-media-mp3-decoder`. Firefox uses exactly these two for
  AAC and MP3. [V] `FF/dom/media/platforms/wmf/WMFDecoderModule.cpp:261-263`.
- Dolby `CLSID_CMSDDPlusDecMFT` (AC-3, E-AC-3; Windows 8+), but AC-3 is no
  longer included from Windows 11 24H2 (section 3.2). [V] MSL
  `medfound/dolby-audio-decoder`; supported-codecs page. Chromium uses MF for
  AC-3 / E-AC-3 / AC-4 / DTS and AAC only behind build flags, enumerating
  `MFT_CATEGORY_AUDIO_DECODER`. [V]
  `CR/media/filters/win/media_foundation_audio_decoder.cc:33-49,86-111,358`.
  Licensing reason for the removal: [I].
- FLAC, ALAC: decode and encode in-box on desktop. Opus: subtype defined for
  Windows 10+, decoder not listed in the codec table. Vorbis: no subtype. [V]
  section 3.2 sources.
- Encode: AAC-LC only (`MF_MT_AUDIO_SAMPLES_PER_SECOND` 44100 or 48000; 1, 2
  or 6 channels, 6 from Windows 10; fixed bitrate list from 12000 bytes/s);
  MP3 encoder `CLSID_MP3ACMCodecWrapper` (Windows 8+). No Opus encoder. [V]
  MSL `medfound/aac-encoder`, `medfound/mp3-audio-encoder`; Opus: [I].
- Audio MFTs are synchronous and cheap. Software Opus / Vorbis / FLAC / AAC
  decoders in the guest (Wasm) are a realistic alternative; Nauta already
  measures FFmpeg H.264 at 135-664 fps single-threaded in Wasm
  (`docs/plans/youtube-playback.md:131-138`), and audio is orders of
  magnitude lighter. [I]

## 6. Zero-copy to the GPU

### 6.1 The constraints

- Decoder output: `DXGI_FORMAT_NV12` (8-bit) or `P010` (10-bit),
  `D3D11_BIND_DECODER`, commonly one texture array. (Section 3.2, 3.3.)
- Sharing rules:
  - "The only resources that can be shared are 2D non-mipmapped textures." [V]
    MSL `api/d3d11/ne-d3d11-d3d11_resource_misc_flag`.
  - Direct3D 11.1 guarantees sharing only for "mipmap level of 1, **array
    size of 1**, bind flags of `SHADER_RESOURCE` and `RENDER_TARGET`
    combined, usage default". The extended format list includes NV12, P010,
    P016. [V] MSL `direct3d11/direct3d-11-1-features#extended-support-for-shared-texture2d-resources`.
  - NV12 sharing with D3D12 needs `D3D11_SHARED_RESOURCE_TIER_2`
    (`D3D11_FEATURE_DATA_D3D11_OPTIONS4::ExtendedNV12SharedTextureSupported`).
    [V] MSL `api/d3d11/ne-d3d11-d3d11_shared_resource_tier`,
    `direct3d11/direct3d-11-4-features`. Dawn enforces it for multi-planar
    formats shared by handle. [V]
    `DAWN/src/dawn/native/d3d11/SharedTextureMemoryD3D11.cpp:70-74`.
  - `IDXGIResource1::CreateSharedHandle` yields an NT handle (works with
    `DuplicateHandle`, so cross-process), callable once per resource;
    `ID3D11Device1::OpenSharedResource1` and `ID3D12Device::OpenSharedHandle`
    open it ("shared resources, shared heaps, and shared fences"). [V] MSL
    `api/dxgi1_2/nf-dxgi1_2-idxgiresource1-createsharedhandle`,
    `api/d3d11_1/nf-d3d11_1-id3d11device1-opensharedresource1`,
    `api/d3d12/nf-d3d12-id3d12device-opensharedhandle`.
  - **Sources disagree**: the docs say `CreateSharedHandle` requires
    `SHARED_NTHANDLE` **and** `SHARED_KEYEDMUTEX`, and that `SHARED` and
    `SHARED_KEYEDMUTEX` are mutually exclusive. Chromium ships
    `SHARED_NTHANDLE | SHARED` (no keyed mutex) for decoder output and
    synchronizes with shared fences instead. [V] MSL pages above vs
    `CR/media/gpu/windows/d3d_decoder_configurator.cc:179-180`.
  - WARP does not support shared resources. [V] MSL
    `api/d3d11/ne-d3d11-d3d11_resource_misc_flag`.
- Synchronization across devices: keyed mutex
  (`IDXGIKeyedMutex::AcquireSync/ReleaseSync`), or D3D11.4 / D3D12 fences
  shared by handle. Chromium waits and signals fences per access and skips
  them on a single device. [V]
  `CR/gpu/command_buffer/service/shared_image/d3d_image_backing.cc:1282-1345`.

### 6.2 What the WebGPU implementations can import

**wgpu** (wasmer-webgpu pins wgpu 29.0.4 and `windows` 0.62.2; backends
Metal, Vulkan, DX12 — [V] `REF/webgpu/Cargo.toml`, `REF/webgpu/Cargo.lock:6028-6029,6194-6195`):
- `wgpu_hal::dx12::Device::texture_from_raw(ID3D12Resource, format,
  dimension, size, mip_level_count, sample_count, drop_callback)`, then
  `wgpu::Device::create_texture_from_hal`. [V]
  `WGPU/wgpu-hal/src/dx12/device.rs:481-505`, `WGPU/wgpu/src/api/device.rs:388`.
  The drop callback is the hook for returning the frame to the decoder pool.
- `Features::TEXTURE_FORMAT_NV12` and `TEXTURE_FORMAT_P010` (DX12, Vulkan,
  Metal), mapped to `DXGI_FORMAT_NV12` / `P010`. [V]
  `WGPU/wgpu-types/src/features.rs:722-745`, `WGPU/wgpu-hal/src/auxil/dxgi/conv.rs:70-71`.
- `dx12::Texture::with_plane_slice` (wgpu 30.0.0, 2026-07-01) wraps one plane
  of an NV12 resource as a single-plane texture; `copy_texture_to_texture`
  can copy one plane of NV12 / P010 into `R8Unorm` / `Rg8Unorm`. [V]
  `WGPU/CHANGELOG.md:572,590`.
- `Features::EXTERNAL_TEXTURE` (WGSL `texture_external`): DX12 and Metal. [V]
  `WGPU/wgpu-types/src/features.rs:747-762`; added in v27.0.0, DX12 first. [V]
  `WGPU/CHANGELOG.md:1750`. wasmer-webgpu documents external textures as not
  creatable on the wgpu host. [V] `REF/webgpu/README.md:224-233`,
  `REF/webgpu/src/host/texture.rs:1`.
- Vulkan backend on Windows:
  `vulkan::Device::texture_from_d3d11_shared_handle(HANDLE, desc)` via
  `VK_KHR_external_memory_win32` with handle type `D3D11_TEXTURE`. [V]
  `WGPU/wgpu-hal/src/vulkan/device.rs:483-515`. Other Vulkan handle types
  (`D3D11_TEXTURE_KMT`, `D3D12_HEAP`, `D3D12_RESOURCE`): [I].
- Not present: any keyed-mutex or fence import in wgpu-hal; no array-slice
  selection in `texture_from_raw`. [V] absent from the files read. The host
  must synchronize itself (flush the D3D11 context and wait, or a shared
  fence it drives through the raw `ID3D12CommandQueue`,
  `wgpu-hal/src/dx12/device.rs:461`). [I]
- wgpu can present to a DirectComposition visual
  (`Dx12SwapchainKind::DxgiFromVisual`, or the caller's own visual through
  `SurfaceTargetUnsafe::CompositionVisual`). [V] `WGPU/CHANGELOG.md:1610-1623`.

**Dawn** (wasmer-webgpu's `dawn` feature):
- `SharedTextureMemoryDXGISharedHandleDescriptor { handle, useKeyedMutex }`,
  `SharedTextureMemoryD3D11Texture2DDescriptor` (same device only),
  `SharedTextureMemoryD3D12ResourceDescriptor`, `SharedFenceDXGISharedHandleDescriptor`.
  [V] `DAWN/src/dawn/dawn.json:2216-2224,2375`,
  `DAWN/src/dawn/native/d3d11/SharedTextureMemoryD3D11.cpp:147-156`,
  `DAWN/src/dawn/native/d3d12/SharedTextureMemoryD3D12.cpp:57-61`.
- Usage: `CreateSharedTextureMemory` -> `CreateTexture` -> `BeginAccess`
  (with fences to wait on, initialized flag) -> queue work -> `EndAccess`
  (returns fences). Textures "must have an array layer count of 1", single
  sample, 2D, one mip. [V] `DAWN/docs/dawn/features/shared_texture_memory.md`.
- D3D12 backend additionally requires
  `D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS` and `DepthOrArraySize == 1`.
  [V] `DAWN/src/dawn/native/d3d12/SharedTextureMemoryD3D12.cpp:85-100`.
- NV12 is `R8BG8Biplanar420Unorm` (feature `DawnMultiPlanarFormats`), P010 is
  `R10X6BG10X6Biplanar420Unorm` (`MultiPlanarFormatP010`); such textures
  "cannot be created directly, only imported with SharedTextureMemory", and
  are sampled per plane (`Plane0Only`, `Plane1Only`) or through
  `wgpu::ExternalTexture`. [V] `DAWN/docs/dawn/features/multi_planar_formats.md`.
- Chromium's selection order when producing a Dawn texture from a video
  frame: wrap the D3D12 resource if the texture is D3D12-capable; else the
  D3D11 texture directly if Dawn runs on the same D3D11 device; else the
  shared handle, with `useKeyedMutex` taken from the texture's flags. [V]
  `CR/gpu/command_buffer/service/shared_image/d3d_image_backing.cc:1057-1087`.

### 6.3 The copy that is usually needed

- Cases that force a copy: the driver wants a texture array; the decoder MFT
  ignores sharing hints; the decoder device differs from the renderer device
  and the texture was not created shared; the format must change (4:2:2 /
  4:4:4 to P010, YUV to BGRA); D3D12 reference-only DPB. (Sections 3.2, 3.3.)
- Two ways: `ID3D11DeviceContext::CopySubresourceRegion(dst, 0, ..., src,
  sliceIndex, box)` when formats match, or
  `ID3D11VideoContext::VideoProcessorBlt` when converting / scaling. Both
  Firefox and Chromium do exactly this. [V]
  `FF/dom/media/platforms/wmf/DXVA2Manager.cpp:1339-1362`,
  `CR/media/gpu/windows/d3d11_copying_texture_wrapper.cc:83-131`.
- Cost: a GPU-to-GPU copy of 3.1 MB (1080p NV12) or 12.4 MB (4K NV12) per
  frame, no CPU touch. Expected well under a millisecond of GPU time at
  1080p. [I] No measurement found in the sources read; Firefox records it
  under `MediaStage::CopyDecodedVideo`
  (`FF/dom/media/platforms/wmf/DXVA2Manager.cpp:1335-1336`), which shows it is
  considered worth tracking.
- For comparison, Nauta's current macOS path copies NV12 planes through guest
  memory and uploads them; that upload is ~3% of a core at 1080p60
  (`docs/plans/youtube-playback.md:209-215`). A GPU-side copy on Windows is
  already better than that. [I]

### 6.4 DirectComposition overlays: the "video layer" alternative

How Chromium does it:
- Video quads become DirectComposition layers. For each, `SwapChainPresenter`
  first tries a **decode swap chain**:
  `IDXGIFactoryMedia::CreateDecodeSwapChainForCompositionSurfaceHandle` over
  the decoder's own NV12 texture array, then
  `IDXGIDecodeSwapChain::PresentBuffer(slice)`. Zero copies. Conditions: NV12
  with `D3D11_BIND_DECODER`, **not shared**, array size > 1, positive
  scale / translation only, and no downscale. [V]
  `CR/ui/gl/swap_chain_presenter.cc:778-830,888-897,1264`. "All subresources
  must be created with the D3D11_BIND_DECODER flag"; decode swap chains are
  "intended for use primarily with YUV surface formats" and cannot use dirty
  rects. [V] MSL
  `api/dxgi1_3/nf-dxgi1_3-idxgifactorymedia-createdecodeswapchainforcompositionsurfacehandle`,
  `api/dxgi1_3/nn-dxgi1_3-idxgidecodeswapchain`.
- Otherwise it creates a YUV swap chain
  (`CreateSwapChainForCompositionSurfaceHandle` on a
  `DCompositionCreateSurfaceHandle` handle, flags
  `DXGI_SWAP_CHAIN_FLAG_YUV_VIDEO | DXGI_SWAP_CHAIN_FLAG_FULLSCREEN_VIDEO`,
  `DXGI_ALPHA_MODE_IGNORE`; format NV12, P010, or BGRA / RGB10A2 fallback) and
  blits each frame into it with `VideoProcessorBlt` (one GPU copy, also does
  scaling, colour conversion, HDR, optional vendor super resolution). [V]
  `CR/ui/gl/swap_chain_presenter.cc:93,496-560,1147,1467-1690,1737-1830`.
- This is in direct tension with WebGPU sharing: a decode swap chain needs an
  unshared array; WebGPU import needs a shared single texture. Chromium picks
  per decoder (`use_shared_handle_`). [V]
  `CR/media/gpu/windows/d3d_decoder_configurator.cc:173-192`.
- Why it matters: DWM can scan a YUV swap chain out on a hardware overlay
  plane (MPO), skipping composition of the video into the window's back
  buffer; that is where most of the power saving for fullscreen and steady
  playback comes from. [I]
- `IMFMediaEngine` produces the same kind of object
  (`GetVideoSwapchainHandle`), which is how protected video is composed. [V]
  section 3.5.

## 7. Audio output

- API: WASAPI. `IMMDeviceEnumerator::GetDefaultAudioEndpoint(eRender,
  eConsole)` -> `IMMDevice::Activate(IAudioClient)` -> `Initialize` ->
  `GetService(IAudioRenderClient, IAudioClock)` -> `Start`. [I] (standard
  sequence; individual calls verified below).
- **Shared mode, event driven**: `AUDCLNT_SHAREMODE_SHARED` +
  `AUDCLNT_STREAMFLAGS_EVENTCALLBACK`; the engine signals an event each
  period; the render thread writes `bufferSize - GetCurrentPadding()` frames.
  Chromium, cubeb and cpal all do this. [V]
  `CR/media/audio/win/core_audio_util_win.cc:1213-1238`,
  `CR/media/audio/win/audio_low_latency_output_win.cc:726-728`,
  cubeb `src/cubeb_wasapi.cpp:2380-2387` (`github.com/mozilla/cubeb`),
  cpal `src/host/wasapi/device.rs:58` (`github.com/RustAudio/cpal`).
- **Format**: shared mode accepts the engine mix format
  (`IAudioClient::GetMixFormat`, float32 at the device rate, typically
  48 kHz [I]). `AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM` inserts "a channel
  matrixer and a sample rate converter"; `AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY`
  selects a better converter and "should be used if the audio is ultimately
  intended to be heard by humans". [V] MSL
  `CoreAudio/audclnt-streamflags-xxx-constants`. cpal sets both for output
  streams so any PCM format is accepted. [V] cpal
  `src/host/wasapi/device.rs:666-668,989-990`. cubeb and Chromium resample
  themselves to the mix format. [V] cubeb `src/cubeb_wasapi.cpp:449-450,1910`;
  Chromium: [I].
- **Latency**: before Windows 10 the engine buffer was always ~10 ms; from
  Windows 10 the driver defines it and `IAudioClient3` can request smaller
  periods. [V] `learn.microsoft.com/en-us/windows-hardware/drivers/audio/low-latency-audio`.
  `IAudioClient3::GetSharedModeEnginePeriod` returns default, fundamental,
  min and max period in frames; `InitializeSharedAudioStream(flags,
  periodInFrames, format, sessionGuid)` takes a multiple of the fundamental
  period and computes the buffer itself. [V] MSL
  `api/audioclient/nf-audioclient-iaudioclient3-initializesharedaudiostream`.
  Typical minimum 128-480 frames at 48 kHz depending on driver: [I].
  cubeb's caution: a low-latency `IAudioClient3` stream "locks the global
  WASAPI engine at that latency" for every other app, so it uses
  `IAudioClient3` only when the requested latency is below the default
  period, never for loopback or capture. [V] cubeb
  `src/cubeb_wasapi.cpp:2138-2176`. For media playback the default 10 ms
  period is the right choice. [I]
- **Clock / A-V sync**: `IAudioClock::GetPosition(&position, &qpc)` returns
  the device position in units of `GetFrequency()` and the
  `QueryPerformanceCounter` time (in 100 ns units) at which it was read:
  "the stream position of the sample that is currently playing through the
  speakers". Extrapolate with the current QPC. `Stop` freezes it. [V] MSL
  `api/audioclient/nf-audioclient-iaudioclock-getposition`. Chromium reads it
  once per render callback to compute played-out frames and delay, and feeds
  a glitch detector. [V]
  `CR/media/audio/win/audio_low_latency_output_win.cc:950-975`. cpal exposes
  the same pair as its callback timestamp. [V] cpal
  `src/host/wasapi/stream.rs:1041-1050`.
- **Thread priority**: MMCSS. Chromium uses
  `AvSetMmThreadCharacteristics(L"Pro Audio")`; cubeb uses `"Audio"` and
  notes "Pro Audio" as a possibility. [V]
  `CR/media/audio/win/audio_low_latency_output_win.cc:789`, cubeb
  `src/cubeb_wasapi.cpp:1516-1519`.
- **Device changes**: `IMMDeviceEnumerator::RegisterEndpointNotificationCallback`
  with an `IMMNotificationClient` (`OnDefaultDeviceChanged`,
  `OnDeviceStateChanged`, `OnPropertyValueChanged`); a stream on a removed or
  reconfigured device fails with `AUDCLNT_E_DEVICE_INVALIDATED` and must be
  rebuilt on the new default. Chromium debounces default-device changes;
  cubeb sets a `reconfigure_event` handled on the render thread and has a
  `CUBEB_STREAM_PREF_DISABLE_DEVICE_SWITCHING` opt-out; cpal implements the
  callback with `#[windows::core::implement]` and maps the error to
  `DeviceNotAvailable`. [V] `CR/media/audio/win/audio_device_listener_win.cc:50,88-148`,
  cubeb `src/cubeb_wasapi.cpp:425-427,654,767-779,1157`, cpal
  `src/host/wasapi/stream.rs:41-117`, `device.rs:372`.
- Volume and mute persist per audio session unless
  `AUDCLNT_STREAMFLAGS_NOPERSIST`. [V] `CR/media/audio/win/core_audio_util_win.cc:1223-1226`.
- Offload (`IAudioClient2`, long hardware buffers for power saving) and
  exclusive mode exist; Chromium supports offload optionally and warns that
  exclusive mode "can lead to bad performance". [V]
  `CR/media/audio/win/audio_low_latency_output_win.cc:389-487,527`.
- `Windows.Media.Audio.AudioGraph` is the WinRT wrapper Microsoft recommends
  for new apps ("Favor AudioGraph"), with `QuantumSizeSelectionMode` for low
  latency. [V] low-latency-audio page. It adds WinRT activation and a mixing
  graph we do not need. [I]

## 8. Protected content

- Hardware-secure playback on Windows goes through Media Foundation's
  Protected Media Path and an OS CDM: "For Windows platform, hardware secure
  decryption is available via PlayReady SL3000". [V]
  `CR/media/base/media_switches.cc:675-681`. The CDM object is
  `IMFContentDecryptionModule` from an `IMFContentDecryptionModuleFactory`
  ("an OS PlayReady CDM"). [V] `CR/media/cdm/win/media_foundation_cdm_util.cc:155-202`.
- Architecture (Edge's explainer, the design Chromium adopted): a utility
  process in a Less Privileged AppContainer hosts the MF CDM and an
  `IMFMediaEngine`; the renderer sends encrypted samples; the GPU process
  receives a DirectComposition surface handle and places it in the visual
  tree. [V] `github.com/MicrosoftEdge/MSEdgeExplainers/blob/main/Media/MFCdm/explainer.md`;
  sandbox type `kMediaFoundationCdm` with LPAC capabilities, [V]
  `CR/sandbox/policy/mojom/sandbox.mojom:81-84`.
- Chrome's default Widevine on Windows is the software CDM (L3), limited by
  services to SD / 720p-class streams; L1-equivalent needs the MF path. [I]
- The plain DXVA decoder rejects encrypted streams (section 3.3). [V]
- Implication: protected playback cannot return frames. It needs a whole
  "player" object (encrypted samples in, a compositor layer out, keys through
  an EME-shaped session API) and a licensed CDM. YouTube and TikTok main
  content are clear streams; Netflix-class services are not. [I]

## 9. COM, threading, Rust, process model

- **Apartments**: MF work-queue threads are MTA; "Objects that are STA-only
  are not supported in Media Foundation"; all `IMFAsyncCallback`
  implementations must be MTA-compatible and `IMFTransform` objects are MTA
  COM objects. The long-function work queue's threads create their own STA.
  Recommendation: `CoInitializeEx(COINIT_MULTITHREADED)`. [V] MSL
  `medfound/media-foundation-and-com`. cubeb initializes its threads as MTA.
  [V] cubeb `src/cubeb_wasapi.cpp:543,1477`.
  A winit / wasmer-gui main thread is an STA for OLE drag-and-drop and
  clipboard [I]; therefore media objects must live on dedicated host threads
  and never on the window thread.
- **Startup**: `MFStartup(MF_VERSION, MFSTARTUP_LITE)` (no sockets) once per
  process, `MFShutdown` at exit; `E_NOTIMPL` on N editions (section 3.2). [V]
  MSL `api/mfapi/nf-mfapi-mfstartup`; Chromium uses `MFSTARTUP_LITE`, [V]
  `CR/media/base/win/mf_initializer.cc:110`. Chromium also pre-loads the MF
  DLLs before the sandbox locks down
  (`PreSandboxMediaFoundationInitialization`). [V] same file, line 154.
- **D3D11 device for video**: `D3D11_CREATE_DEVICE_VIDEO_SUPPORT`,
  `ID3D10Multithread::SetMultithreadProtected(TRUE)`. [V]
  `FFM/libavutil/hwcontext_d3d11va.c:625,688`,
  `FF/dom/media/platforms/wmf/DXVA2Manager.cpp:702`. Must be on the **same
  adapter** (LUID) as the renderer's device for handle sharing; Chromium
  tracks the GPU process adapter LUID for this. [V]
  `CR/media/renderers/win/media_foundation_renderer.h:199-201`.
- **Synchronous vs asynchronous**: a sync MFT is driven from one thread with
  blocking `ProcessOutput`; an async MFT calls back on MF work-queue threads.
  A host worker thread per codec instance with a command queue covers both
  and matches the "host never calls the guest" rule of wasmer-webgpu
  (`REF/webgpu/docs/architecture.md`, "The host never calls into the guest").
  [I]
- **Rust bindings**: the `windows` crate 0.62.2 (2025-10-06, latest on
  crates.io) has the feature `Win32_Media_MediaFoundation`
  (`IMFTransform`, `IMFDXGIDeviceManager`, `ICodecAPI`, ...), plus
  `Win32_Graphics_Direct3D11/12`, `Dxgi`, `Win32_Media_Audio`. [V]
  crates.io API for `windows` (feature list of 0.62.2). wgpu-hal already
  depends on that version. [V] `REF/webgpu/Cargo.lock:6194-6195`.
  The unreleased `windows` 0.100.0 on the repository's master branch
  reorganizes Win32 features to "follow header groups, such as `handleapi`";
  expect churn. [V] `github.com/microsoft/windows-rs/blob/master/crates/libs/windows/readme.md`,
  `.../Cargo.toml`. Implementing COM callbacks (`IMFAsyncCallback`,
  `IMMNotificationClient`) uses `#[windows::core::implement]`, as cpal does.
  [V] cpal `src/host/wasapi/stream.rs:110`.
  Existing crates: `cpal` (WASAPI output, used widely); no maintained
  WebCodecs-shaped MF decode crate known. [I]
- **Sandboxing untrusted bitstreams**: with MFTs, Microsoft's parser
  (`msmpeg2vdec.dll`, codec-pack DLLs, vendor MFTs) runs in the host process;
  with DXVA, our parser builds the picture parameters and the driver consumes
  them. Browsers contain this in a restricted process (Firefox RDD / GPU,
  Chromium GPU process and the LPAC MF utility process). [V] sections 3.2,
  8. The wasmer-media host runs in the embedder's process (`wasmer run`, the
  Nauta launcher); Nauta already notes that VideoToolbox parses page data
  outside the Wasm sandbox (`docs/plans/youtube-playback.md:121-122`). A
  parser that runs **in the guest** (Wasm) and emits already-validated DXVA
  structures would keep the untrusted parsing inside the sandbox, which
  neither browser can do. [I]

## 10. Capture (one paragraph)

Camera and microphone capture go through Media Foundation capture sources
(`MFEnumDeviceSources`, `IMFSourceReader` over the device source, or the
higher-level `IMFCaptureEngine`), which can deliver D3D11 NV12 textures
through the same `IMFDXGIDeviceManager` mechanism; Chromium's
`kMediaFoundationD3D11VideoCapture` is enabled by default while its zero-copy
variant is not ([V] `CR/media/base/media_switches.cc:1620-1625`; GStreamer
ships `mfvideosrc`, [V] `GST/sys/mediafoundation/plugin.cpp:231`). Screen and
window capture use `Windows.Graphics.Capture`
(`GraphicsCaptureItem` + `Direct3D11CaptureFramePool` delivering BGRA D3D11
textures, with a system picker and a capture border), or DXGI Desktop
Duplication for whole outputs [I]; audio loopback uses WASAPI
`AUDCLNT_STREAMFLAGS_LOOPBACK`, with per-process loopback on Windows 11 ([V]
`CR/media/base/media_switches.cc:2002-2003`). Capture produces the same two
object kinds as decode (a GPU video frame, a PCM buffer), so it needs no new
frame types in the ABI, only sources and permission prompts. [I]

## 11. Unverified or conflicting points to re-check before building

- Whether the in-box H.264 decoder MFT honours `MF_SA_D3D11_SHARED_WITHOUT_MUTEX`
  and extra bind flags on all drivers (Firefox relies on it; the docs
  describe it only for the sample allocator). [I]
- `SHARED_NTHANDLE | SHARED` without keyed mutex: used by Chromium, contrary
  to the `CreateSharedHandle` documentation. [V] both.
- How many current drivers report single-texture mode (bit 14) versus arrays;
  no data found. [I]
- Opus decoder MFT presence on stock Windows 10 / 11. [I]
- Media Foundation on a D3D12 device manager: API names and minimum build. [I]
- GPU cost of the per-frame copy; no published number found. [I]
- Whether the Media Feature Pack on N editions restores VP9 / AV1 / HEVC or
  only the base MF codecs. [I]

## Implications for the wasmer-media design

1. **Make the decoder a WebCodecs-shaped object: `configure(codec string,
   description, hints)`, `decode(chunk)`, `flush`, `reset`, `close`, outputs
   pulled by the guest.** Both viable Windows backends (MFT, DXVA) take one
   access unit at a time and neither wants a container (3.1). Source Reader
   and Media Engine do not fit and should not shape the ABI.
2. **Carry `description` (avcC / hvcC / av1C / AudioSpecificConfig) and
   length-prefixed samples as WebCodecs does; the host converts.** The H.264
   MFT requires Annex B with in-band SPS / PPS (3.2); DXVA needs parsed
   headers (3.3); VideoToolbox wants the opposite of Annex B. Only a
   host-side conversion keeps the guest portable.
3. **`isConfigSupported` must be an asynchronous, per-config host probe, and
   "unsupported" must be a normal answer.** On Windows the answer depends on
   SKU (N editions: no MF at all, `E_NOTIMPL`), Store packs (HEVC, AV1),
   Windows version (AC-3 gone in 24H2), GPU driver profiles and maximum
   resolution (3.2, 3.3). The guest keeps its software decoder (FFmpeg in
   Wasm, as Nauta has today) as the fallback; the host should not promise a
   software path.
4. **Outputs arrive asynchronously and possibly several per input, or none;
   expose them as events drained by `poll` / `wait`, like wasmer-webgpu's
   event records.** Sync MFTs return `NEED_MORE_INPUT`, async MFTs raise
   `HaveOutput` on work-queue threads, decoders reorder (3.2). The host runs
   one worker thread per codec instance in the MTA; the window thread is
   never used (9).
5. **Output format changes are in-band: every frame carries its own coded
   size, visible rect, format (NV12, P010, I420, BGRA) and colour
   description.** `MF_E_TRANSFORM_STREAM_CHANGE` arrives after the input was
   queued, and resolution switches happen at any key frame in MSE playback
   (3.2). Do not put the output format in `configure`.
6. **A `latencyMode` / `optimizeForLatency` hint is required on decoders and
   encoders**; it maps to `CODECAPI_AVLowLatencyMode` (with the `VT_UI4`
   quirk) and to no-B-frame encoder settings (3.2, 4).
7. **A video frame is an opaque host handle with explicit `close`, and the
   decoder's pool is finite.** DXVA picture buffers are a fixed set (codec
   DPB + 1 in Chromium; 11 extra in Firefox's zero-copy mode, which turns
   itself off above 14 outstanding frames) (3.2, 3.3). The ABI must state a
   maximum number of unreleased frames per decoder and what happens beyond it
   (decode stalls, or the host copies the frame out of the pool).
8. **Give frames three ways out, in this order of cost:** (a) attach to a
   host-composited **video layer** (DirectComposition swap chain on Windows,
   zero or one GPU copy, overlay-eligible), (b) **import into the guest's
   WebGPU device** as a texture or external texture (one GPU copy in the
   common case on Windows), (c) **`copyTo` guest memory** (read-back; always
   available; the only path for software frames and for WARP). (6.2-6.4.)
9. **The WebGPU import must be a joint extension with wasmer-webgpu, keyed by
   the two handle tables** (a media frame handle in, a `WGPUTexture` /
   external-texture handle out), with a release hook back to the decoder
   pool. On the wgpu host it maps to `texture_from_raw` +
   `create_texture_from_hal` with `TEXTURE_FORMAT_NV12` / `P010`, sampling
   the planes as `R8` + `RG8` views (wasmer-webgpu's wgpu host cannot create
   `GPUExternalTexture` today); on Dawn to `SharedTextureMemory` + fences +
   `ExternalTexture`. Both need array size 1 (6.2). Nauta already uploads
   NV12 as R8 + RG8 and converts in Skia Graphite
   (`docs/plans/youtube-playback.md:187-191`), so a two-plane import is
   enough for the first consumer.
10. **The host, not the guest, decides copy versus zero-copy, and the ABI must
    not expose texture arrays, keyed mutexes or fences.** Whether a frame is
    a shared single texture, an array slice that must be copied, or a
    D3D12 reference-only picture is a per-driver fact (3.3, 6.1). The import
    call returns a texture; whether a `CopySubresourceRegion` /
    `VideoProcessorBlt` happened is reported only as a statistic.
11. **The decoder must be created against the adapter the guest's WebGPU
    device uses** (same LUID), so `configure` needs an optional "pair with
    this WebGPU device / adapter" argument; without it, frames are only
    guaranteed to support `copyTo` and video layers (9).
12. **Start with the MFT backend for H.264 + AAC, then add direct DXVA for
    VP9 / AV1 / HEVC.** MFT gives H.264 hardware and software decode and AAC
    with a few hundred lines and matches Nauta's existing
    `/bib-media/h264` device semantics. But YouTube above 1080p and most of
    its catalogue at high quality is VP9 / AV1, whose MFTs are
    hardware-only and (AV1) pack-dependent, while DXVA needs only the driver
    (3.2, 3.3). The ABI must therefore not leak MFT concepts
    (no "stream change" errors, no media-type negotiation).
13. **Consider guest-side parsing for the DXVA route.** If the guest library
    (Wasm) does bitstream parsing and DPB management and passes the host
    validated picture parameters + slice data, untrusted parsing stays in the
    sandbox and the host backend becomes thin (9). This would be a second,
    lower-level import set ("stateless decode", in V4L2 terms) under the same
    guest-facing API. Worth a design decision before v0, since it changes
    what the host must validate.
14. **Audio output is a separate object from decoding: a PCM sink with a
    host clock.** `open(sampleRate, channels, format)`; the host resamples
    (`AUTOCONVERTPCM | SRC_DEFAULT_QUALITY`); the guest writes frames and
    reads `(framesPlayed, hostTimeNs)` pairs derived from
    `IAudioClock::GetPosition` + QPC, and uses that as the media clock for
    video (7). Device changes are host-handled (stream rebuilt on the new
    default) and surfaced as an event carrying the new latency and a clock
    discontinuity, never as a fatal error.
15. **Pull, not push, for audio too**: the guest cannot be called from the
    WASAPI render thread. The sink needs a host-side ring buffer with a
    stated capacity, a "frames free" query, and a wait primitive; the default
    10 ms shared-mode period is adequate, and `IAudioClient3` low latency
    should be opt-in because it changes the engine period for the whole
    system (7).
16. **Encoder config mirrors `VideoEncoderConfig` one-to-one** (codec,
    size, framerate, bitrate, bitrateMode, latencyMode, scalabilityMode,
    hardwareAcceleration, avc.format, contentHint) plus per-frame
    `keyFrame` and optional QP; all of it has a direct `ICodecAPI` mapping
    (4). Input should accept the same frame handles decode produces (D3D11
    NV12 textures go straight into hardware encoder MFTs).
17. **Keep a "player"-shaped object out of v0 but reserve the layer
    concept.** Protected content and the most power-efficient clear path both
    end in a host-owned compositor layer fed by the OS pipeline
    (`IMFMediaEngine` swap-chain handle, section 3.5, 8). A video layer that
    today takes frames from a wasmer-media decoder can later take a
    host-driven source; an ABI that only knows "frames into WebGPU" cannot.
18. **Version and feature discovery must be cheap and explicit**
    (`abi_version`, a capabilities blob): Windows capability varies more than
    any other host (SKU, packs, driver, WARP, remote desktop), and the same
    guest binary must run where the import module is absent, as Nauta's
    in-tab build does today.

## Open questions

1. Does the in-box H.264 decoder MFT reliably produce shareable,
   shader-readable single textures when asked (the Firefox recipe), across
   Intel, AMD, NVIDIA and Qualcomm drivers, or must the host always copy?
   Needs a hardware matrix test.
2. What share of current drivers prefer array-of-textures (bit 14) so that
   DXVA output can be shared without a copy? Chromium has the telemetry
   (`Media.D3D11VideoDecoder.UnusedPictureBufferCount.*`), not published.
3. Which component owns the DirectComposition tree: wasmer-gui (window),
   wasmer-webgpu (it can already present to a visual), or wasmer-media? A
   video layer under or over the WebGPU surface needs a shared visual tree
   and z-order contract among the three projects.
4. D3D11 or D3D12 for the decoder device? wgpu is on D3D12; D3D12 video
   avoids cross-API sharing but Chromium still keeps it off by default, and
   reference-only DPBs force an output copy on some drivers. Is D3D11 decode +
   NT-handle share into D3D12 the safer default?
5. How does the host synchronize a D3D11-written texture with wgpu's D3D12
   queue without fence support in wgpu-hal: flush + event query on D3D11
   before hand-off, or a shared fence waited on the raw command queue? Does
   this need an upstream wgpu change?
6. Guest-side parser for DXVA (implication 13): is the extra guest code
   (H.264 / HEVC / VP9 / AV1 header parsing and DPB logic, e.g. from FFmpeg's
   hwaccel layer compiled to Wasm) acceptable, and how does the host validate
   picture parameters cheaply?
7. HDR: P010 + HDR10 metadata reaches the screen correctly only through a
   video-processor / swap-chain path with colour-space signalling. Is HDR in
   scope for v0, and does WebGPU import of P010 need tone mapping in the
   guest?
8. Windows on ARM (Qualcomm): MF hardware decode availability and the
   x86-64-only restriction Chromium applies to MF protected playback. Which
   architectures does the native host target first?
9. N editions and missing codec packs: should the host surface an actionable
   reason ("install HEVC Video Extensions") through the ABI, or just
   "unsupported"?
10. Opus and Vorbis: rely on guest-side software decoders everywhere (uniform,
    sandboxed) and use host decoders only for AAC / AC-3-class codecs with
    licensing constraints?
11. Is a DRM path (`IMFMediaEngine` + PlayReady, EME-shaped sessions) a goal
    at all? It determines whether the "player" object in implication 17 is
    ever needed on Windows.
12. Should the existing file-device protocol (`/bib-media/h264`) be kept as a
    compatibility transport for hosts without the import module, or retired
    once wasmer-media imports exist?
