# Apple media stack as a wasmer-media native backend

Research date: 2026-11-11. Scope: VideoToolbox, CoreMedia, CoreVideo, AVFoundation,
AudioToolbox/CoreAudio as the backend of the native (Rust) host on macOS, with iOS in mind.

## 0. Sources, tags, and how claims were checked

Tags: **[V]** = read in a primary source, cited right there. **[I]** = inferred or from
memory, not checked.

Citation prefixes:

| Prefix | Meaning |
|---|---|
| `SDK:` | `/Library/Developer/CommandLineTools/SDKs/MacOSX27.0.sdk/System/Library/Frameworks/` (public headers of the macOS 27.0 SDK installed on this machine) |
| `WK:` | `third_party/WebKit/Source/` (checkout `aec9d2ad958e`, committed 2026-06-07) |
| `CR:` | `https://raw.githubusercontent.com/chromium/chromium/main/media/gpu/mac/` (fetched 2026-11-11; line numbers are of the raw file where given) |
| `FX:` | `https://raw.githubusercontent.com/mozilla-firefox/firefox/main/dom/media/platforms/apple/AppleVTDecoder.cpp` (fetched 2026-11-11) |
| `FF:` | `https://raw.githubusercontent.com/FFmpeg/FFmpeg/master/libavcodec/videotoolbox.c` (fetched 2026-11-11) |
| `WGPU29:` | `~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/` (crates wgpu, wgpu-core, wgpu-hal, wgpu-types 29.0.4; wgpu-hal 30.0.1) |
| `REFS:` | `$SCRATCH/refs/` (sibling checkouts) |
| `PROBE` | A measurement on this machine: macOS 27.0 (build 26A428), Apple M5 Max. Script: `videotoolbox/probes/first-pass/vt_probe.py` (ctypes calls to `VTIsHardwareDecodeSupported`, `VTRegisterSupplementalVideoDecoderIfAvailable`, `VTCopyVideoEncoderList`), plus `ls`/`plutil` of system bundles. Results hold for this OS and chip only. |

The local SDK headers carry `API_AVAILABLE(...)` annotations, so they are the source for
"since which OS" wherever a header declares the symbol.

## 1. What Nauta already uses

File: `tools/wasix/browser-page/native-media.rs`.

- The decoder is a file device at `/bib-media/h264`, driven by `write` (32-byte header + payload: configure with `avcC`, decode, drain) and `pread` (64-byte frame header, then planes). No Wasm imports. [V] `native-media.rs:1-26`
- One `VTDecompressionSession` per open file. Format description from `CMVideoFormatDescriptionCreateFromH264ParameterSets` over the SPS/PPS parsed out of `avcC`. [V] `native-media.rs:180-194, 393-400`
- Decoder specification: `kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder = true`. Output attributes: pixel format list `['420v', '420f']` and an empty `kCVPixelBufferIOSurfacePropertiesKey` dictionary. [V] `native-media.rs:401-409`
- Decode is **synchronous**: flags are 0 (or `kVTDecodeFrame_DoNotOutputFrame`), so the callback runs before `VTDecompressionSessionDecodeFrame` returns, in decode order. It runs inside `tokio::task::spawn_blocking`. The guest reorders. [V] `native-media.rs:146-148, 339-343`
- The sample is copied once into a `CMBlockBuffer` (`CMBlockBufferCreateWithMemoryBlock` + `CMBlockBufferReplaceDataBytes`). [V] `native-media.rs:327-332`
- Frames leave as bytes: the pixel buffer is locked read-only and, when the IOSurface holds Y then UV contiguously, that address range is handed out without a host copy; otherwise the planes are copied. The guest then uploads the planes to the GPU itself. [V] `native-media.rs:484-506`
- Color: BT.709 if the `kCVImageBufferYCbCrMatrixKey` attachment says so, else guessed from height > 576; full range from `'420f'`. No primaries, transfer, or HDR. [V] `native-media.rs:473-475`
- `kVTInvalidSessionErr` (-12903) and `kVTVideoDecoderMalfunctionErr` (-12911) replace the session and wait for the next key frame; 30 consecutive failed frames fail the decoder. [V] `native-media.rs:231-234, 348-360`
- Limits: H.264 only, macOS only, frames up to 4096x4096, audio decoded by FFmpeg in the guest and discarded. [V] `native-media.rs:48-50, 472`; `docs/plans/youtube-playback.md:28-30, 47`
- Measured cost (1080p60 H.264, one core): FFmpeg + GPU YUV 49%; VideoToolbox 28.7%; + staged uploads 26-27%; + composited video layer 21-22%; Chrome on the same page 14.6%. Of the remaining ~21%, VideoToolbox is ~6% and plane upload ~3%. The plan's next step is zero-copy import of the IOSurface planes, which "needs a WebGPU host import". [V] `docs/plans/youtube-playback.md:175-183, 209-221`

## 2. Video decode: VTDecompressionSession

### 2.1 Session creation

- `VTDecompressionSessionCreate(allocator, videoFormatDescription, videoDecoderSpecification, destinationImageBufferAttributes, outputCallback, &session)`; macOS 10.8, iOS 8.0. The callback may be NULL only if every decode uses `...DecodeFrameWithOutputHandler`. [V] `SDK:VideoToolbox.framework/Headers/VTDecompressionSession.h:100-130`
- The format description carries the codec configuration record. There are two ways to build it:
  - H.264/HEVC from parameter sets: `CMVideoFormatDescriptionCreateFromH264ParameterSets` (macOS 10.9, iOS 7) and `...FromHEVCParameterSets` (needs VPS+SPS+PPS, count >= 3, NAL length 1, 2 or 4). [V] `SDK:CoreMedia.framework/Headers/CMFormatDescription.h:1237-1280`
  - Any codec: `CMVideoFormatDescriptionCreate(allocator, codecType, width, height, extensions, &out)` with `kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms` = dictionary from the four-char atom name to the atom payload. [V] `SDK:CoreMedia.framework/Headers/CMFormatDescription.h:250-261, 1200`
- The atom names engines pass: `avcC`, `hvcC`, `vpcC`, `av1C`, and `esds` for MPEG-4 Part 2. [V] `FF:862-889`; `FX:796-802`; `WK:WebCore/platform/graphics/cocoa/CMUtilities.mm:870-876`
- WebKit builds every MSE video format this way: `CMVideoFormatDescriptionCreate` with the extension atoms, plus `FullRangeVideo`, color primaries, transfer function, YCbCr matrix, and pixel aspect ratio extensions. [V] `WK:WebCore/platform/graphics/cocoa/CMUtilities.mm:328-386`
- Chromium synthesizes a 12-byte `vpcC` for VP9 (version 1, profile, level 51, bit depth, chroma, range, primaries, transfer, matrix) and passes the stream's `av1C` for AV1, adding a `BitsPerComponent` extension. [V] `CR:vt_config_util.mm` (functions `SetVp9CodecConfigurationBox`, `SetAv1CodecConfigurationBox`)
- AV1 details reported by developers (not Apple): the `av1C` payload must have the sequence header OBU appended or session creation fails with -12911, and the first decoded sample must start with the sequence header or the callback reports -12909. There is no `CMVideoFormatDescriptionCreateFromAV1...` helper. [V, community posts, not Apple staff] https://developer.apple.com/forums/thread/739953
- Codec four-char codes: `'avc1'` H.264, `'hvc1'` HEVC, `'muxa'` HEVC with alpha, `'dvh1'` Dolby Vision HEVC, `'mp4v'`, `'vp09'`, `'av01'`, ProRes `'apcn'`/`'apch'`/`'ap4h'`/... [V] `SDK:CoreMedia.framework/Headers/CMFormatDescription.h:641-684`
- Input samples are `CMSampleBuffer`s over a `CMBlockBuffer`. H.264/HEVC payloads are length-prefixed NAL units (the length size given to the format description), not Annex B. [I] (The existing device already feeds "length-prefixed NAL units" [V] `native-media.rs:15`.)
- A format change mid-stream: ask `VTDecompressionSessionCanAcceptFormatDescription`; if false, drain and create a new session. [V] `SDK:.../VTDecompressionSession.h:279-289`. WebKit only does the switch on a sync sample and otherwise reports bad data. [V] `WK:WebCore/platform/graphics/cocoa/WebCoreDecompressionSession.mm:265-275`. Chromium drains active decodes, destroys, recreates. [V] `CR:video_toolbox_decompression_session_manager.mm` (`Process`)

### 2.2 Decode flags and threading

- `VTDecodeFrameFlags`: `EnableAsynchronousDecompression = 1<<0`, `DoNotOutputFrame = 1<<1`, `1xRealTimePlayback = 1<<2` ("OK to use a low-power mode that can not decode faster than 1x realtime"), `EnableTemporalProcessing = 1<<3`. [V] `SDK:VideoToolbox.framework/Headers/VTErrors.h:76-101`
- With both the async and temporal flags clear, "your output callback function will be called before VTDecompressionSessionDecodeFrame returns". With either set, the call may return first. [V] `SDK:.../VTDecompressionSession.h:166-171`
- With temporal processing clear, the decoder "should emit every frame once that frame's decoding is done -- frames may not be delayed indefinitely". With it set, it may delay frames until `VTDecompressionSessionFinishDelayedFrames` or invalidation. [V] `SDK:.../VTErrors.h:90-94`
- `FinishDelayedFrames` may return before the frames are emitted; `WaitForAsynchronousFrames` waits and implies the former. [V] `SDK:.../VTDecompressionSession.h:264-300`
- If the decode call returns an error there is no callback. One sample buffer holding several frames produces several callbacks with the same refcon. [V] `SDK:.../VTDecompressionSession.h:158-159, 174-176`
- Apple's guidance (WWDC 2020 session 10090): enable asynchronous decode "for optimal performance"; "Decoder output is serialized"; blocking inside the output callback causes back pressure through the decoder. [V] https://developer.apple.com/videos/play/wwdc2020/10090/
- The callback arrives on a VideoToolbox thread, not the caller's. Chromium names it `OnOutputOnAnyThread` and posts to its own task runner. [V] `CR:video_toolbox_decompression_session.cc`
- What each engine passes:

| Engine | Flags | Source |
|---|---|---|
| WebKit | `EnableAsynchronousDecompression \| EnableTemporalProcessing`, plus `DoNotOutputFrame` for non-displaying samples and `1xRealTimePlayback` when it is far enough ahead | [V] `WK:.../WebCoreDecompressionSession.mm:559-563` |
| Chromium | `EnableAsynchronousDecompression` only | [V] `CR:video_toolbox_decompression_session.cc` (`DecodeFrame`) |
| Firefox | `EnableAsynchronousDecompression`, plus `DoNotOutputFrame` | [V] `FX:269-280` |
| FFmpeg | 0 (synchronous), then `WaitForAsynchronousFrames` | [V] `FF:760-766` |
| Nauta | 0 (synchronous) | [V] `native-media.rs:339-343` |

- Session properties worth setting: `kVTDecompressionPropertyKey_RealTime` (default true; false lowers pipeline priority), `MaximizePowerEfficiency` (macOS 10.14; mutually exclusive with RealTime), `ThreadCount`, `OutputPoolRequestedMinimumBufferCount`, `ReducedResolutionDecode`, `OnlyTheseFrames` (all, non-droppable, I-frames, key frames), `PropagatePerFrameHDRDisplayMetadata` (macOS 11), `AllowBitstreamToChangeFrameDimensions` (macOS 15, relevant to AV1). [V] `SDK:VideoToolbox.framework/Headers/VTDecompressionProperties.h:91, 197, 211, 220, 264, 306-310, 396, 457`

### 2.3 Output order: the host must reorder

- VideoToolbox does not promise presentation order. Every engine reorders itself:
  - Firefox pushes each output into a queue sorted by time and pops while its length exceeds `mMaxRefFrames`, which it computes from the SPS (`H264::ComputeMaxRefFrames`, `H265::ComputeMaxRefFrames`); low-latency mode and the other codecs (VP9, AV1) use 0. [V] `FX:150-151, 417-418, 701, 916-924`
  - Chromium runs its own bitstream parsers (`H264Decoder`, `H265Decoder`, `VP9Decoder`, `AV1Decoder`) only to learn the output order; `VideoToolboxOutputQueue` emits a picture when it is both scheduled by the parser and fulfilled by VideoToolbox. [V] `CR:video_toolbox_video_decoder.cc:179-209`; `CR:video_toolbox_output_queue.cc`
  - WebKit sets the temporal flag and still keeps decoded samples in a `MediaSampleReorderQueue`. [V] `WK:WebCore/platform/graphics/cocoa/VideoMediaSampleRenderer.h:216`
- VP9 superframes and AV1 temporal units must be submitted whole; `show_existing_frame` produces an output with no decode. Chromium handles both in its accelerators. [V] `CR:video_toolbox_vp9_accelerator.cc:47-112`; `CR:video_toolbox_av1_accelerator.cc:106-129`
- Whether `kVTDecodeFrame_EnableTemporalProcessing` actually yields display order for H.264/HEVC is not stated in the header and was not tested. [I]

### 2.4 Hardware selection

- `kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder`: true allows hardware, false forbids it; "In MacOS 10.15 and later, hardware decode is enabled in VTDecompressionSessions by default". Declared macOS 10.9, iOS 17.0. [V] `SDK:.../VTDecompressionProperties.h:140-152`
- `kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder`: session creation fails if hardware is not possible. Listed reasons: no hardware capability, unsupported format or configuration, "the hardware decode resources on the machine are busy". [V] `SDK:.../VTDecompressionProperties.h:154-172`
- `kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder` (read with `VTSessionCopyProperty`) reports the outcome. [V] `SDK:.../VTDecompressionProperties.h:174-183`; used at `WK:.../WebCoreDecompressionSession.mm:663`
- Multi-GPU: `Required/PreferredDecoderGPURegistryID`, `UsingGPURegistryID`. [V] `SDK:.../VTDecompressionProperties.h:423-449`
- Chromium sets Enable = YES and Require = YES unless software decoding is allowed (macOS only; empty spec on iOS). [V] `CR:video_toolbox_decompression_session_manager.mm` (`CreateSession`)
- `VTIsHardwareDecodeSupported(codecType)`: macOS 10.13, iOS 11.0. [V] `SDK:.../VTDecompressionSession.h:331`
- `VTSessionCopySupportedPropertyDictionary` lists the properties a given session supports. [V] `SDK:VideoToolbox.framework/Headers/VTSession.h:36-52`
- `VTRegisterSupplementalVideoDecoderIfAvailable(codecType)`: macOS 11.0, **iOS/tvOS/visionOS 26.2**. Header text: such decoders "will not work in applications which have not performed this opt in. For broadest ecosystem compatibility, we encourage use of platform-standard formats such as H.264, HEVC, and AV1." [V] `SDK:VideoToolbox.framework/Headers/VTUtilities.h:50-61`; https://developer.apple.com/documentation/videotoolbox/vtregistersupplementalvideodecoderifavailable(_:).md
- WebKit uses a private capability query for AV1: `VTCopyAV1DecoderCapabilitiesDictionary` with `kVTDecoderCodecCapability_SupportedProfiles`, `...PerProfileSupport`, `kVTDecoderProfileCapability_IsHardwareAccelerated`, `...MaxDecodeLevel`, `...MaxPlaybackLevel`. These are not in the public headers. [V] `WK:WebCore/platform/graphics/cocoa/AV1UtilitiesCocoa.mm:75-103`

### 2.5 Output pixel buffers

- `destinationImageBufferAttributes` is a `CVPixelBuffer` attributes dictionary. Keys: `kCVPixelBufferPixelFormatTypeKey` (one number or an array), `kCVPixelBufferIOSurfacePropertiesKey` ("presence requests buffer allocation via IOSurface"), `kCVPixelBufferMetalCompatibilityKey` (macOS 10.11, iOS 8), width/height. [V] `SDK:CoreVideo.framework/Headers/CVPixelBuffer.h:232-247`
- Formats: `'420v'`/`'420f'` 8-bit 4:2:0 biplanar video/full range (NV12); `'x420'`/`'xf20'` 10-bit 4:2:0 biplanar, "10 bits in the MSBs of 16bits" (P010); `'x422'`, `'x444'` and full-range `'xf22'`, `'xf44'`; `'v0a8'` = 420v plus a full-range 8-bit alpha plane. [V] `SDK:CoreVideo.framework/Headers/CVPixelBuffer.h:79-80, 111-117`
- Requesting a format the decoder does not produce natively inserts a `VTPixelTransferSession` conversion; Apple says to avoid that. [V] https://developer.apple.com/videos/play/wwdc2020/10090/
- Chromium requests exactly one format, derived from the stream: 4:2:0/4:2:2/4:4:4 x 8/10 bit biplanar, video or full range, `'v0a8'` when the stream has alpha. It does not set IOSurface keys and relies on the output being IOSurface-backed. Its comment lists formats seen with no attributes: 12-bit `'tv20'`/`'tv22'`/`'tv44'`, 10-bit `'p420'`/`'p422'`/`'p444'`, 8-bit `'420v'`/`'422v'`/`'444v'`, and "there is no definitive list". [V] `CR:video_toolbox_decompression_session_manager.mm` (`CreateSession`)
- Chromium has an experiment (off by default) to request lossless-compressed formats `'&8v0'`, `'&xv0'`, ... when `CVIsCompressedPixelFormatAvailable` (macOS 12, iOS 15). [V] same file; formats at `SDK:CoreVideo.framework/Headers/CVPixelBuffer.h:151-161`
- Firefox requests `IOSurfaceProperties {kIOSurfaceIsGlobal: true}`, one of the four 8/10-bit 4:2:0 biplanar formats, and `kCVPixelBufferOpenGLCompatibilityKey`; in software-image mode it requests planar `'y420'` and copies. [V] `FX:848-889`
- WebKit requests no pixel format: `kCVPixelBufferIOSurfaceCoreAnimationCompatibilityKey`, `kCVPixelBufferPreferRealTimeCacheModeIfEveryoneDoesKey`, empty `IOSurfaceProperties`; on OS 26+ it uses the renderer's `recommendedPixelBufferAttributes` instead. [V] `WK:.../WebCoreDecompressionSession.mm:71-78`; `WK:.../VideoMediaSampleRenderer.mm:659-666`; `SDK:AVFoundation.framework/Headers/AVSampleBufferVideoRenderer.h:252-256`
- Color metadata rides on the buffer as attachments: `kCVImageBufferYCbCrMatrixKey` (709, 601, 240M, 2020), `kCVImageBufferColorPrimariesKey` (709, EBU 3213, SMPTE C, P22, DCI-P3, P3-D65, 2020), `kCVImageBufferTransferFunctionKey` (709, 240M, UseGamma, sRGB, 2020, ST 428-1, ST 2084 PQ, HLG, Linear), `kCVImageBufferMasteringDisplayColorVolumeKey` (24 bytes), `kCVImageBufferContentLightLevelInfoKey` (4 bytes). [V] `SDK:CoreVideo.framework/Headers/CVImageBuffer.h:73-101`; sizes at `SDK:CoreMedia.framework/Headers/CMFormatDescription.h:897-899`
- CoreVideo converts both ways between these strings and the ITU-T H.273 integer code points that WebCodecs `VideoColorSpace` uses: `CVYCbCrMatrixGetIntegerCodePointForString`, `CVColorPrimariesGetIntegerCodePointForString`, `CVTransferFunctionGetIntegerCodePointForString`, and the `...GetStringForIntegerCodePoint` inverses (macOS 10.13, iOS 11). [V] `SDK:CoreVideo.framework/Headers/CVImageBuffer.h:135-146`
- Visible rectangle: `CVImageBufferGetCleanRect`; Chromium uses it as `visible_rect` and the buffer size as `coded_size`. [V] `CR:video_toolbox_frame_converter.cc` (`Convert`)
- When macOS and Chromium disagree on a frame's color space, Chromium removes the scanout (overlay) usage and composites itself. [V] same function

### 2.6 Errors and session loss

- Codes: `kVTInvalidSessionErr` -12903, `kVTVideoDecoderBadDataErr` -12909, `kVTVideoDecoderUnsupportedDataFormatErr` -12910, `kVTVideoDecoderMalfunctionErr` -12911, `kVTVideoDecoderNotAvailableNowErr` -12913, `kVTCouldNotFindVideoDecoderErr` -12906, `kVTFormatDescriptionChangeNotSupportedErr` -12916, `kVTVideoDecoderReferenceMissingErr` -17694, `kVTVideoDecoderNeedsRosettaErr` -17692. [V] `SDK:VideoToolbox.framework/Headers/VTErrors.h:29-74`
- WebKit: every error except `kVTVideoDecoderReferenceMissingErr` is non-recoverable for that decode; `kVTInvalidSessionErr` tears the session down and asks the player to flush and re-enqueue ("VTDecompressionSession got invalidated, requesting flush"). [V] `WK:.../WebCoreDecompressionSession.mm:298-301`; `WK:.../VideoMediaSampleRenderer.mm:580-583`
- FFmpeg marks `reconfig_needed` on `kVTVideoDecoderMalfunctionErr` or `kVTInvalidSessionErr` and recreates the session before the next frame. [V] `FF:1062-1077`
- Chromium treats any callback error as a fatal platform decode failure and lets the upper layer fall back. [V] `CR:video_toolbox_decompression_session_manager.mm` (`OnOutput`)
- Causes of `kVTInvalidSessionErr`: sleep/wake, a GPU switch, and on iOS the app moving to the background. [I] (Nauta's own notes say "sleep/wake" [V] `docs/plans/youtube-playback.md:118-120`.)
- iOS documents the background case for the high-level renderer: "When the application enters a state where use of video decoder resources is not permissible", `requiresFlushToResumeDecoding` becomes YES and the status becomes failed until `flush`. [V] `SDK:AVFoundation.framework/Headers/AVSampleBufferDisplayLayer.h:128-134`

### 2.7 Codec availability

Measured on this machine (PROBE: macOS 27.0, M5 Max):

| Codec | `VTIsHardwareDecodeSupported` |
|---|---|
| `avc1`, `hvc1`, `muxa`, `dvh1`, `av01`, `apcn`, `jpeg` | true |
| `vp09` | **false** before `VTRegisterSupplementalVideoDecoderIfAvailable('vp09')`, **true** after |
| `mp4v`, `vp08` | false |

System decoder bundles present in `/System/Library/Video/Plug-Ins/`: `AV1DecoderSW`, `AV1EncoderSW`, `AppleGVAVPXDecoder` (registers `vp09`), `AppleH264SW`, `AppleMP4V`, `AppleH263`, `AppleVideoDecoder`, `AppleProResHWDecoder`, `AppleProResCodec`, `VCPHEVC`, `JPEGVideoDecoder`. [V] PROBE

Per codec:

- **H.264**: hardware everywhere supported; a system software decoder exists (`AppleH264SW.bundle`). [V] PROBE. Chromium advertises Baseline..High, 4096x4096 max. [V] `CR:video_toolbox_video_decoder.cc:481-489`
- **HEVC**: `VTIsHardwareDecodeSupported` exists since macOS 10.13/iOS 11 [V] SDK header above; hardware support by chip generation [I]. Chromium advertises up to 8192x8192 including RExt, and notes hardware HEVC has a 64x64 minimum on ARM so it allows the OS software decoder. [V] `CR:video_toolbox_video_decoder.cc:469-476, 521-540`
- **HEVC with alpha** (`'muxa'`): hardware decode reported true [V] PROBE; output format `'v0a8'` [V] Chromium, 2.5.
- **VP9**: needs the supplemental registration, macOS 11+; iOS only from 26.2 (2.4). WebKit enables VP9 when the hardware decoder exists, and falls back to its bundled libvpx software decoder only on Macs without a battery; on iOS/visionOS hardware only. Profiles 0 and 2, 4:2:0, 8/10 bit, level <= 6. [V] `WK:WebCore/platform/graphics/cocoa/VP9UtilitiesCocoa.mm:194-262`. Chromium: profiles 0 and 2, macOS only, "TODO: Enable VP9 on iOS". [V] `CR:video_toolbox_video_decoder.cc:47-56, 491-507`
- **VP8**: no VideoToolbox decoder [V] PROBE; WebKit uses libvpx (`VideoDecoder::isVPXSupported`). [V] `WK:.../VP9UtilitiesCocoa.mm:210-213`
- **AV1**:
  - Hardware decode first shipped in A17 Pro and the M3 family. [I] (secondary sources only: https://bitmovin.com/blog/apple-av1-support/ ; a WebKit bug from 2026 speaks of "M3+ and A18+ devices" https://bugs.webkit.org/show_bug.cgi?id=311593, not opened here.) Hardware decode is present on this M5 Max without any registration call. [V] PROBE
  - A system software AV1 decoder exists as a bundle on macOS 27.0 (`com.apple.AV1DecoderSW`, version 1.0, `VTCodecType av01`). [V] PROBE
  - It is not a public feature. VideoToolbox exports `kVTVideoDecoderSpecification_EnableAppleOnlySWAV1`, `kVTVideoDecoderSpecification_RequireSWAV1`, `kVTDecompressionPropertyKey_AV1FilmGrainMode` in both the macOS 26.5 and 27.0 SDK `.tbd` files, and none of them appears in any public header. [V] `/Library/Developer/CommandLineTools/SDKs/MacOSX26.5.sdk/System/Library/Frameworks/VideoToolbox.framework/VideoToolbox.tbd` and the 27.0 equivalent; `grep` over `SDK:VideoToolbox.framework/Headers` finds nothing
  - Which OS first shipped the software AV1 decoder, and whether a third-party process on pre-M3 hardware can reach it, was **not verified**. Secondary sources say Safari plays AV1 only with hardware decode. [I]
  - Chromium advertises AV1 Main only, up to 8192x8192, gated on `VTIsHardwareDecodeSupported(kCMVideoCodecType_AV1)`. [V] `CR:video_toolbox_video_decoder.cc:62-65, 510-518`
- **ProRes**: hardware decode true [V] PROBE; some decoders need `VTRegisterProfessionalVideoWorkflowVideoDecoders()` first. [V] `FF:970`; https://developer.apple.com/videos/play/wwdc2020/10090/
- **MPEG-4 Part 2, H.263, MPEG-1/2, JPEG**: codec types exist [V] `SDK:.../CMFormatDescription.h:644-656`; MPEG-4 Part 2 is software only here [V] PROBE.
- **MV-HEVC** (stereo): `VTIsStereoMVHEVCDecodeSupported`, multi-image output handler, macOS 14/iOS 17. [V] `SDK:.../VTDecompressionSession.h:344, 475-480`
- **Media Extensions** (third-party decoders as app extensions, macOS 15 only): `VTCopyVideoDecoderExtensionProperties`. [V] `SDK:VideoToolbox.framework/Headers/VTUtilities.h:63-73`

### 2.8 Limits

- No documented per-process or system-wide session limit was found. The only documented signal is "hardware decode resources on the machine are busy" on a Require-hardware create, and `kVTVideoDecoderNotAvailableNowErr`. [V] `SDK:.../VTDecompressionProperties.h:166-169`; `SDK:.../VTErrors.h:42`
- Chromium bounds in-flight decodes per decoder at 4 (`GetMaxDecodeRequests`). [V] `CR:video_toolbox_video_decoder.cc:106-110`
- WebKit decodes one sample at a time and stops when the decoded queue reaches 133 ms ahead of the clock; it resumes below 100 ms. Compressed queue water marks are 30 and 15 samples. [V] `WK:.../VideoMediaSampleRenderer.mm:77-81, 491-519`
- A developer reports 8K AV1 hardware decode failing where 4K works. [V, community] https://developer.apple.com/forums/thread/739953

## 3. Video encode: VTCompressionSession

- API: `VTCompressionSessionCreate`, `PrepareToEncodeFrames`, `EncodeFrame` / `EncodeFrameWithOutputHandler`, `CompleteFrames(untilPTS)`, `GetPixelBufferPool`, `Invalidate`; macOS 10.8, iOS 8. [V] `SDK:VideoToolbox.framework/Headers/VTCompressionSession.h:142-336`
- Output is a `CMSampleBuffer` (length-prefixed NAL units; parameter sets in its format description). [I]
- Encoders on this machine, from `VTCopyVideoEncoderList` (PROBE):

| Codec | Hardware | Software |
|---|---|---|
| H.264 `avc1` | `...videoencoder.ave.avc` | `...videoencoder.h264` |
| HEVC `hvc1` | `...videoencoder.ave.hevc` | `...videoencoder.hevc.vcp` |
| HEVC with alpha `muxa` | yes | yes |
| ProRes 422 Proxy/LT/422/HQ, 4444, 4444 XQ | yes | yes |
| JPEG | yes | yes |
| H.263, depth/disparity HEVC | partly | yes |
| **AV1** | **none listed** | **none listed** |
| VP8, VP9 | none | none |

- AV1 encode: not in the public encoder list on an M5 Max with macOS 27.0, although `AV1EncoderSW.bundle` exists and VideoToolbox exports a private `kVTVideoEncoderSpecification_EnableAppleOnlySWAV1`. [V] PROBE; same `.tbd` files as 2.7. So AV1 encode is unavailable to third parties here. Hardware AV1 encode on other Apple chips: sources conflict, not verified. [I]
- Chromium's VideoToolbox encoder maps only H.264 and HEVC. [V] `CR:vt_video_encode_accelerator_mac.mm:395-398`
- Hardware selection: `kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder` / `Require...` (macOS 10.9, iOS 17.4), `kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder`, `kVTVideoEncoderSpecification_EncoderID`. [V] `SDK:VideoToolbox.framework/Headers/VTCompressionProperties.h:792, 811, 822`; `SDK:.../VTCompressionSession.h:100`
- Low-latency rate control: `kVTVideoEncoderSpecification_EnableLowLatencyRateControl` (macOS 11.3, iOS 14.5). It enforces infinite GOP, no B-frames or look-ahead, High profiles only, a temporal layer structure. [V] `SDK:.../VTCompressionProperties.h:1195-1212`. At introduction it was H.264 only and "always uses a hardware-accelerated video encoder". [V] https://developer.apple.com/videos/play/wwdc2021/10158/. Chromium notes that macOS 14+ supports SVC HEVC encoding on Apple silicon only, and enables low latency only for hardware encoders with SVC support. [V] `CR:vt_video_encode_accelerator_mac.mm:274-298, 517-527`
- When hardware is busy the encoder returns `kVTVideoEncoderNotAvailableNowErr` or `kVTCouldNotCreateInstanceErr`; Chromium retries. [V] `CR:vt_video_encode_accelerator_mac.mm:1388-1389, 1533-1534, 1599-1600`

Mapping WebCodecs `VideoEncoderConfig` / encode options to VideoToolbox (keys [V] at the cited header lines; the pairing is [V] where Chromium is cited, else [I]):

| WebCodecs | VideoToolbox | Since | Source |
|---|---|---|---|
| `codec` avc1.PPCCLL / hvc1 | `kVTCompressionPropertyKey_ProfileLevel` = `kVTProfileLevel_H264_{Baseline,Main,High,ConstrainedBaseline,ConstrainedHigh}_AutoLevel`, `kVTProfileLevel_HEVC_{Main,Main10,Main42210}_AutoLevel` | 10.8; constrained 12.0; 4:2:2 10-bit 12.3 | `SDK:...VTCompressionProperties.h:434-476`; `CR:...:305-320` |
| `width`, `height` | arguments of `VTCompressionSessionCreate` | 10.8 | [I] |
| `bitrate` | `AverageBitRate` | 10.8 | `SDK:...:214`; `CR:...:1477-1479` |
| `bitrateMode: "constant"` | `ConstantBitRate` | 13.0 / iOS 16 | `SDK:...:349` |
| `bitrateMode: "variable"` | `AverageBitRate` + `DataRateLimits` [bytes, seconds, ...]; or `VariableBitRate`, `VBVMaxBitRate`, `VBVBufferDuration` | 10.8; 26.0 | `SDK:...:249, 375-406` |
| `bitrateMode: "quantizer"` + per-frame `quantizer` | `kVTEncodeFrameOptionKey_BaseFrameQP`, if `SupportsBaseFrameQP` | 12.0 / iOS 15 | `SDK:...:865, 910`; `CR:...:1352-1356` |
| `framerate` | `ExpectedFrameRate` | 10.8 | `SDK:...:659`; `CR:...:1466` |
| `latencyMode: "realtime"` | `RealTime` = true, `AllowFrameReordering` = false, low-latency spec key, `MaxFrameDelayCount` | 10.9; 10.8; 11.3 | `SDK:...:184, 580, 613`; `CR:...:1787-1795, 1852` |
| `hardwareAcceleration` | Enable/Require hardware spec keys | 10.9 / iOS 17.4 | `SDK:...:792, 811`; `CR:...:488-500` |
| `scalabilityMode: "L1T2"` | `BaseLayerFrameRateFraction` = 0.5; base layer marked by `kCMSampleAttachmentKey_IsDependedOnByOthers` | 11.3 / iOS 14.5 | `SDK:...:682`; `CR:...:694, 969-971`; WWDC21 10158 |
| `encode(frame, {keyFrame: true})` | `kVTEncodeFrameOptionKey_ForceKeyFrame` | 10.8 | `SDK:...:880`; `CR:...:1347` |
| key frame interval (not in WebCodecs) | `MaxKeyFrameInterval`, `MaxKeyFrameIntervalDuration` | 10.8 | `SDK:...:144, 161`; Chromium sets 7200 frames / 240 s `CR:...:1828-1840` |
| `alpha: "keep"` | codec `HEVCWithAlpha`, `AlphaChannelMode`, `TargetQualityForAlpha` | 10.15 / iOS 13 | `SDK:...:279, 1084-1086` |
| `colorSpace`, HDR | `ColorPrimaries`, `TransferFunction`, `YCbCrMatrix`, `MasteringDisplayColorVolume`, `ContentLightLevelInfo`, `HDRMetadataInsertionMode` | 10.8; 10.13; 11.0 | `SDK:...:520, 1000-1062`; `CR:...:107-134` |
| `avc.format: "annexb" \| "avc"` | no key: the host converts the output | | [I] |
| `contentHint` | no direct key | | [I] |

- Long-term reference frames exist (`EnableLTR`, `AcknowledgedLTRTokens`, `ForceLTRRefresh`, macOS 12/iOS 15) but have no WebCodecs equivalent. [V] `SDK:...VTCompressionProperties.h:1257-1302`

## 4. Audio decode and encode

- Mechanism: `AudioConverterNew(&inASBD, &outASBD, &converter)`, set `kAudioConverterDecompressionMagicCookie`, then pull with `AudioConverterFillComplexBuffer`, which calls an input proc for packets. Encoding is the same in the other direction; `kAudioConverterCompressionMagicCookie` returns the codec config. [V] `WK:WebCore/platform/audio/cocoa/AudioSampleBufferConverter.mm:196, 215-217, 367-371`; `SDK:AudioToolbox.framework/Headers/AudioConverter.h:137-140, 235-236`
- Format IDs: `kAudioFormatMPEG4AAC` `'aac '`, `_HE` `'aach'`, `_HE_V2` `'aacp'`, `_LD` `'aacl'`, `_ELD` `'aace'`, `kAudioFormatMPEGD_USAC` `'usac'`, `kAudioFormatMPEGLayer3` `'.mp3'`, `kAudioFormatAC3` `'ac-3'`, `kAudioFormatEnhancedAC3` `'ec-3'`, `kAudioFormatFLAC` `'flac'`, `kAudioFormatOpus` `'opus'`, `kAudioFormatAppleLossless` `'alac'`, `kAudioFormatULaw`, `kAudioFormatALaw`, `kAudioFormatAPAC`. [V] `SDK:CoreAudioTypes.framework/Headers/CoreAudioBaseTypes.h:393-433`
- Opus: `kAudioFormatOpus` since macOS 10.13 / iOS 11.0. [V] https://developer.apple.com/documentation/coreaudiotypes/kaudioformatopus.md. FLAC: same OS versions per Apple's symbol page. [I] (seen via search result, page not opened)
- WebKit's WebCodecs audio decoder maps codec strings to: AAC (LC, LD, HE v2, ELD), MP3, Opus, A-law, mu-law, FLAC, Vorbis (`'vorb'`), PCM. [V] `WK:WebCore/platform/audio/cocoa/AudioDecoderCocoa.cpp:139-161, 265`
- On macOS the Opus and Vorbis decoders are not registered by default in WebKit's process: it `dlopen`s `/System/Library/Components/AudioCodecs.component/Contents/MacOS/AudioCodecs`, looks up `ACOpusDecoderFactory` / `ACVorbisDecoderFactory`, and calls `AudioComponentRegister`. On other platforms it returns false from this path. [V] `WK:WebCore/platform/graphics/cocoa/WebMAudioUtilitiesCocoa.mm:71-98, 398-404, 508-522`. Whether a plain `AudioConverterNew` with `kAudioFormatOpus` works without that step was not tested. [I]
- WebKit rejects Opus with more than 2 channels and requires a `description` for FLAC and Vorbis. [V] `WK:.../AudioDecoderCocoa.cpp:259-266`
- Magic cookies:
  - AAC: the cookie is derived from the `description`; WebKit asks `AudioFormatGetProperty(kAudioFormatProperty_FormatInfo, cookie)` to fill the ASBD (sample rate, channels, frames per packet) and falls back to the config's sample rate and channel count. [V] `WK:.../AudioDecoderCocoa.cpp:272-289`. The exact cookie layout expected for AAC (raw AudioSpecificConfig versus an `esds` descriptor) was not verified. [I]
  - Opus: the cookie is the 19-byte-plus `OpusHead` identification header (magic, version, channels, pre-skip LE16, input rate LE32, gain LE16, mapping family). WebKit parses it for `preSkip` and writes the same layout when encoding. [V] `WK:.../WebMAudioUtilitiesCocoa.mm:296-345, 425-446`
- Priming / encoder delay:
  - `kAudioConverterPrimeInfo` holds `AudioConverterPrimeInfo { leadingFrames, trailingFrames }`; `kAudioConverterPrimeMethod` is `Pre` (0), `Normal` (1, default) or `None` (2). [V] `SDK:AudioToolbox.framework/Headers/AudioConverter.h:232-233, 353-404`
  - Decoding Opus, WebKit sets `PrimeInfo.leadingFrames = preSkip` so the converter drops the pre-skip. [V] `WK:.../AudioSampleBufferConverter.mm:252-255`
  - Encoding, WebKit reads `PrimeInfo.leadingFrames` back as the encoder delay, attaches `kCMSampleBufferAttachmentKey_TrimDurationAtStart` to the first packets, and reports it in the Opus cookie's pre-skip. [V] `WK:.../AudioSampleBufferConverter.mm:259-265, 321`; `WK:WebCore/platform/audio/cocoa/AudioEncoderCocoa.cpp:233-234`
  - Encoder settings WebKit uses: `kAudioConverterEncodeBitRate`, `kAudioCodecPropertyBitRateControlMode`, `kAudioCodecPropertyQualitySetting`, `kAudioCodecPropertyDelayMode`, `kAudioConverterPropertyMaximumOutputPacketSize`. [V] `WK:.../AudioSampleBufferConverter.mm:238-293, 334-353`
  - AAC decoder priming is 2112 frames for AAC-LC. [I]
- WebKit encodes FLAC and MP3 differently from AAC/Opus (special cases) [V] `WK:.../AudioEncoderCocoa.cpp:118-135`; a system MP3 encoder does not exist [I].
- `AVAudioConverter` is the Objective-C wrapper over the same engine. [I]
- For MSE playback WebKit does not decode audio itself: compressed audio `CMSampleBuffer`s go straight to `AVSampleBufferAudioRenderer`, which "can decompress and play compressed or uncompressed audio". [V] `WK:WebCore/platform/graphics/avfoundation/AudioVideoRendererAVFObjC.mm:260`; `SDK:AVFoundation.framework/Headers/AVSampleBufferAudioRenderer.h:18`

## 5. Higher-level pipeline

### 5.1 The pieces

| Object | What it is | Since | Source |
|---|---|---|---|
| `AVSampleBufferDisplayLayer` | "a subclass of CALayer that can decompress and display compressed or uncompressed video frames" | macOS 10.8, iOS 8 | [V] `SDK:AVFoundation.framework/Headers/AVSampleBufferDisplayLayer.h:34-37` |
| `AVSampleBufferVideoRenderer` | the same queue without being a layer; the layer exposes one as `sampleBufferRenderer`; the layer's own enqueue/flush methods are deprecated as of macOS 15 / iOS 18 | macOS 14, iOS 17 | [V] `SDK:.../AVSampleBufferVideoRenderer.h:54-57`; `SDK:.../AVSampleBufferDisplayLayer.h:112, 246` |
| `AVSampleBufferAudioRenderer` | decodes and plays audio; `volume`, `muted`, `audioTimePitchAlgorithm`, `audioOutputDeviceUniqueID` (macOS only), `flushFromSourceTime:` | macOS 10.13, iOS 11 | [V] `SDK:.../AVSampleBufferAudioRenderer.h:18-23, 69-81, 179-197` |
| `AVSampleBufferRenderSynchronizer` | one `CMTimebase` for several renderers; `rate`, `setRate:time:`, `setRate:time:atHostTime:` (11.3), periodic and boundary time observers, `delaysRateChangeUntilHasSufficientMediaData` | macOS 10.13, iOS 11 | [V] `SDK:.../AVSampleBufferRenderSynchronizer.h:21-99, 157-168` |
| `AVQueuedSampleBufferRendering` | the shared protocol: `enqueueSampleBuffer:`, `flush`, `readyForMoreMediaData`, `requestMediaDataWhenReadyOnQueue:usingBlock:`, `hasSufficientMediaDataForReliablePlaybackStart` | | [V] `SDK:.../AVSampleBufferVideoRenderer.h:125-202` |

- Clock: the synchronizer's timebase "will be driven by the clock of an added AVSampleBufferAudioRenderer"; with no audio renderer the source is the host time clock (`mach_absolute_time`). [V] `SDK:.../AVSampleBufferRenderSynchronizer.h:31-37`
- Frame timing: an enqueued buffer is shown at its output presentation timestamp on the control timebase; `kCMSampleAttachmentKey_DisplayImmediately` and `kCMSampleAttachmentKey_DoNotDisplay` change that; a `kCMSampleBufferAttachmentKey_EmptyMedia` marker schedules removal. [V] `SDK:.../AVSampleBufferDisplayLayer.h:86-112`
- Uncompressed frames must be IOSurface-backed `CVPixelBuffer`s. [V] `SDK:.../AVSampleBufferDisplayLayer.h:106-108`
- Power hints: `expectMinimumUpcomingSampleBufferPresentationTime:`, `expectMonotonicallyIncreasingUpcomingSampleBufferPresentationTimes` (macOS 14.4, iOS 17.4). [V] `SDK:.../AVSampleBufferVideoRenderer.h:226-250`
- Frame readback from the renderer: `copyDisplayedPixelBuffer` (14.4 / 17.4). [V] `SDK:.../AVSampleBufferVideoRenderer.h:221`
- Picture in Picture from a sample buffer layer: `AVPictureInPictureController.ContentSource(sampleBufferDisplayLayer:playbackDelegate:)`, macOS 12, iOS 15. [V] `SDK:AVKit.framework/Headers/AVPictureInPictureController_AVSampleBufferDisplayLayerSupport.h:100-119`
- DRM: `AVContentKeySession` with key system `AVContentKeySystemFairPlayStreaming` (macOS 10.12.4, iOS 10.3) or `ClearKey` (10.13 / 11); recipients are added with `addContentKeyRecipient:`. WebKit declares the display layer and the audio renderer as `AVContentKeyRecipient`s. The layer reports `outputObscuredDueToInsufficientExternalProtection` (HDCP). [V] `SDK:AVFoundation.framework/Headers/AVContentKeySession.h:27-30, 184`; `WK:.../AudioVideoRendererAVFObjC.mm:75-78`; `SDK:.../AVSampleBufferDisplayLayer.h:221-237`
- `AVStreamDataParser` is private API (WebKit imports it from its SPI header): `appendStreamData:` in, delegate callbacks `didParseStreamDataAsAsset:` (init segment) and `didProvideMediaData:forTrackID:mediaType:flags:` (one `CMSampleBuffer` per sample) plus content-key init data out. [V] `WK:WebCore/PAL/pal/spi/cocoa/AVStreamDataParserSPI.h:35-43`; `WK:WebCore/platform/graphics/avfoundation/objc/SourceBufferParserAVFObjC.mm:103-141, 242-255`. WebKit has its own WebM parser beside it (`SourceBufferParserWebM.cpp`). [V] directory listing `WK:WebCore/platform/graphics/cocoa/`
- `AVPlayer` / `AVURLAsset` play progressive files and HLS from a URL with no access to samples; `AVPlayerItemVideoOutput` (`copyPixelBufferForItemTime:itemTimeForDisplay:`) pulls decoded frames out. [V] `SDK:AVFoundation.framework/Headers/AVPlayerItemOutput.h:166-220`; behavior summary [I]

What the high-level path gives and costs:

| | AVSampleBufferDisplayLayer / renderers | VTDecompressionSession + own presentation |
|---|---|---|
| Decode + display scheduling | the system does both | the host does both |
| Access to frames | none by default (`copyDisplayedPixelBuffer` only) | every frame, as `CVPixelBuffer` |
| Composition | must sit in a `CALayer` tree; the window server composites it (overlay planes possible) [I] | the application's GPU renderer samples the frame |
| HDR tone mapping, color management | by the system [I] | the application's job |
| PiP, AirPlay, FairPlay, HDCP | available (sources above; AirPlay [I]) | not available |
| A/V sync | `AVSampleBufferRenderSynchronizer` | the application's clock |
| CSS-style effects, transforms over video, canvas/WebGL/WebGPU import | not possible on the layer itself | possible |

### 5.2 How WebKit chooses today (checkout of 2026-06-07)

One player, `MediaPlayerPrivateMediaSourceAVFObjC`, owns one `AudioVideoRendererAVFObjC`. [V] `WK:WebCore/platform/graphics/avfoundation/objc/MediaPlayerPrivateMediaSourceAVFObjC.mm:95-116`. That object owns an `AVSampleBufferRenderSynchronizer`, one `AVSampleBufferAudioRenderer` per audio track, and a `VideoMediaSampleRenderer` wrapping the layer or video renderer. [V] `WK:.../AudioVideoRendererAVFObjC.mm:89, 923-944, 1172, 1215, 1264-1268`

The decision, step by step:

1. `HTMLMediaElement` sets `VideoRendererPreference::PrefersDecompressionSession` when the setting `MediaSourcePrefersDecompressionSession` is on. [V] `WK:WebCore/html/HTMLMediaElement.cpp:1871-1873, 2007-2008`
2. That setting defaults to **true on Apple silicon and false on x86/x86_64** in WebKit, and false in WebKitLegacy. [V] `WK:WebKit/Shared/WebPreferencesDefaultValues.cpp:161-168`; `WK:WTF/Scripts/Preferences/UnifiedWebPreferences.yaml:5360-5373`
3. Per sample, `VideoMediaSampleRenderer::enqueueSample` creates a `WebCoreDecompressionSession` when there is no renderer at all, or when (the preference is set, or the codec is VP8, or it is VP9 without a hardware decoder, or a session is already in use) and (the sample is not protected, or `UseDecompressionSessionForProtectedContent` is set). Otherwise the **compressed** sample goes straight to `[renderer enqueueSampleBuffer:]`. [V] `WK:WebCore/platform/graphics/cocoa/VideoMediaSampleRenderer.mm:430-448`
4. With a session: samples are queued, decoded one at a time on a work queue (flags in 2.2), each decoded `CVPixelBuffer` is wrapped in a new `CMSampleBuffer` (`CMSampleBufferCreateReadyWithImageBuffer`) and **still enqueued into the AVSampleBufferDisplayLayer / AVSampleBufferVideoRenderer** for display. [V] `WK:.../WebCoreDecompressionSession.mm:385-395`; `WK:.../VideoMediaSampleRenderer.mm:675-681`
5. In parallel the decoded sample sits in a reorder queue. A dispatch timer source attached to the synchronizer's `CMTimebase` (`CMTimebaseAddTimerDispatchSource`) fires at each frame's end time to purge late frames, count drops, and report "frame available" with its presentation time. [V] `WK:.../VideoMediaSampleRenderer.mm:359-381, 683-686, 752-846`
6. Software VP8/VP9 take the same path with WebCore's own `VideoDecoder` (libvpx) in place of VideoToolbox. [V] `WK:.../WebCoreDecompressionSession.mm:425-451, 604-651`
7. Protected content: `canUseDecompressionSession()` is false once the stream has protected video unless `UseDecompressionSessionForProtectedContent` (default on only for visionOS). Then the layer decrypts and decodes. [V] `WK:.../AudioVideoRendererAVFObjC.mm:1404-1411`; `WK:WTF/Scripts/Preferences/UnifiedWebPreferences.yaml:8936-8949`
8. No layer at all: when a decompression session can be used and rendering is not accelerated, WebKit sets the video renderer to nil ("Using renderless video renderer") and consumes frames only through the frame-available callback. [V] `WK:.../AudioVideoRendererAVFObjC.mm:1100-1117`
9. Sizing the session's output: `recommendedPixelBufferAttributes` of the renderer when available, else the defaults in 2.5. [V] `WK:.../VideoMediaSampleRenderer.mm:659-666`
10. Session loss: `kVTInvalidSessionErr` leads to `notifyWhenRequiresFlushToResume`, and the player re-enqueues from a sync sample. [V] `WK:.../VideoMediaSampleRenderer.mm:580-583`; `WK:.../MediaPlayerPrivateMediaSourceAVFObjC.mm:234`
11. Playback start can be pinned to a host time: `[m_synchronizer setRate:rate time:kCMTimeInvalid atHostTime:cmHostTime]`. [V] `WK:.../AudioVideoRendererAVFObjC.mm:1766-1773`

So on Apple silicon WebKit now decodes MSE video with `VTDecompressionSession` itself and uses the display layer only as a timed presenter of decoded IOSurfaces. On Intel, and for FairPlay content, the layer does the decoding. An option to move the whole renderer into the GPU process exists and is off (`MediaSourceUseRemoteAudioVideoRenderer`, status testable). [V] `WK:WTF/Scripts/Preferences/UnifiedWebPreferences.yaml:5376-5389`

## 6. Zero-copy to the GPU

### 6.1 CVPixelBuffer to Metal

- `CVPixelBufferGetIOSurface(pixelBuffer)` then `-[MTLDevice newTextureWithDescriptor:iosurface:plane:]` (macOS 10.11, iOS 11.0) gives one `MTLTexture` per plane with no copy. [V] `SDK:Metal.framework/Headers/MTLDevice.h:717`
- `CVMetalTextureCacheCreateTextureFromImage(allocator, cache, buffer, attrs, pixelFormat, width, height, planeIndex, &out)` (macOS 10.11, iOS 8) does the same through a cache. The header's own examples: `MTLPixelFormatR8Unorm` at full size for plane 0 and `MTLPixelFormatRG8Unorm` at width/2 x height/2 for plane 1 of a biplanar 4:2:0 buffer. [V] `SDK:CoreVideo.framework/Headers/CVMetalTextureCache.h:72-119`
- 10-bit biplanar planes map to `R16Unorm` / `RG16Unorm` with the value in the high bits. [V] format layout `SDK:CoreVideo.framework/Headers/CVPixelBuffer.h:111`; Metal format choice [I] (Dawn states R16/RG16 for P010, see 6.3)
- Lifetime hazard: a released pixel buffer returns its IOSurface to the `CVPixelBufferPool` and the decoder reuses it. Apple: "We need to ensure that IOSurfaces are not recycled while still being used by Metal". Either hold `IOSurfaceIncrementUseCount` until the command buffer's completion handler, or keep the `CVMetalTexture` alive until then; the texture cache "is generally simpler to use in a safe manner". [V] https://developer.apple.com/videos/play/wwdc2020/10090/
- Chromium keeps the `CVImageBuffer` retained until the GPU sync token of the frame's last use has passed, and sets `read_lock_fences_enabled`. [V] `CR:video_toolbox_frame_converter.cc` (`Convert`, `OnVideoFrameReleased`)
- Chromium wraps the IOSurface in a shared image with usages display-read, scanout, raster-read, GLES2-read, and WebGPU-read when the pixel format is "WebGPU compatible". [V] same file

### 6.2 wgpu (what wasmer-webgpu uses)

- wasmer-webgpu's native host depends on wgpu 29.0.4 (not 30 yet, because of a js-sys constraint), with an optional Dawn backend behind a `dawn` feature. [V] `REFS:webgpu/Cargo.toml:33-35, 49-52`
- It rejects external textures today: "external texture bindings are not supported". [V] `REFS:webgpu/src/host/bind.rs:88-89, 171-174`; `REFS:webgpu/src/host/texture.rs:1`
- wgpu 29 has the pieces:
  - `Device::as_hal::<Metal>()` then `raw_device()` yields the `MTLDevice`. [V] `WGPU29:wgpu-29.0.4/src/api/device.rs:578`; `WGPU29:wgpu-hal-29.0.4/src/metal/device.rs:396`
  - `wgpu_hal::metal::Device::texture_from_raw(raw: Retained<dyn MTLTexture>, format, raw_type, array_layers, mip_levels, copy_size)` wraps an existing Metal texture. [V] `WGPU29:wgpu-hal-29.0.4/src/metal/device.rs:358-374` (also in 30.0.1 at `:415`)
  - `unsafe Device::create_texture_from_hal::<A>(hal_texture, &TextureDescriptor)` turns it into a `wgpu::Texture`. [V] `WGPU29:wgpu-29.0.4/src/api/device.rs:325-344`
  - `Device::create_external_texture(&ExternalTextureDescriptor, planes: &[&TextureView])` builds a WebGPU external texture from plane views. [V] `WGPU29:wgpu-29.0.4/src/api/device.rs:346-358`
  - `ExternalTextureDescriptor { width, height, format, yuv_conversion_matrix: [f32; 16], gamut_conversion_matrix: [f32; 9], src_transfer_function, dst_transfer_function, sample_transform, load_transform }`; formats `Rgba`, `Nv12`, `Yu12`. [V] `WGPU29:wgpu-types-29.0.4/src/texture/external_texture.rs:12-19, 64-138`
  - `Features::EXTERNAL_TEXTURE` is advertised by the **Metal and DX12** backends, not by Vulkan or GLES, in both 29.0.4 and 30.0.1. [V] `WGPU29:wgpu-hal-29.0.4/src/metal/adapter.rs:1050`, `.../dx12/adapter.rs:484`; `WGPU29:wgpu-hal-30.0.1/src/metal/adapter.rs:1198`, `.../dx12/adapter.rs:486` (no match in vulkan or gles adapters)
  - `objc2-metal` 0.3.2 binds `newTextureWithDescriptor_iosurface_plane`. [V] `WGPU29:objc2-metal-0.3.2/src/generated/MTLDevice.rs:997`
- So a zero-copy path on macOS with the current dependency is: IOSurface -> two `MTLTexture`s (plane 0 R8, plane 1 RG8) -> `texture_from_raw` -> `create_texture_from_hal` -> views -> `create_external_texture` (Nv12) or two ordinary texture bindings. Each step exists [V above]; the chain as a whole was not run. [I]
- wgpu has no 10-bit external texture format in 29 (enum is Rgba, Nv12, Yu12). P010 would need two ordinary `R16Unorm`/`Rg16Unorm` textures and conversion in the application's shader. [V] enum; consequence [I]
- A Firefox bug open in 2026 reports wrong NV12 color handling for macOS IOSurface external textures. [I] (search result only: https://bugzilla.mozilla.org/show_bug.cgi?id=2071520)

### 6.3 Dawn

- Feature `SharedTextureMemoryIOSurface`; chained descriptor `SharedTextureMemoryIOSurfaceDescriptor { ioSurface: void*, allowStorageBinding: bool = true }`. [V] https://dawn.googlesource.com/dawn/+/refs/heads/main/docs/dawn/features/shared_texture_memory.md ; https://raw.githubusercontent.com/google/dawn/main/src/dawn/dawn.json (lines 2227-2236, fetched 2026-11-11)
- Access is bracketed: `BeginAccess` / `EndAccess` "must wrap usage of the texture on the queue", carry the initialized state and shared fences, and "only one texture may have access to the memory at a time". Fence types include `MTLSharedEvent`. Textures must be 2D, single-sampled, one mip, one layer. [V] same two sources (`dawn.json:2424-2430`)
- Multi-planar formats: `R8BG8Biplanar420Unorm` (NV12, feature `DawnMultiPlanarFormats`), `R10X6BG10X6Biplanar420Unorm` (P010, `MultiPlanarFormatP010`), `R8BG8A8Triplanar420Unorm` (NV12A, experimental, macOS 10.15+), 4:2:2 and 4:4:4 variants (experimental). They "cannot be created directly, only imported with SharedTextureMemory". Planes are selected with `TextureAspect::Plane0Only/Plane1Only/Plane2Only`. Default usages: `TextureBinding` and `CopySrc`. [V] https://dawn.googlesource.com/dawn/+/refs/heads/main/docs/dawn/features/multi_planar_formats.md

### 6.4 Presenting without the application's renderer

- A decoded IOSurface can also be handed to Core Animation directly (`CALayer.contents = IOSurface`, or the display layer as WebKit does), which lets the window server use an overlay. [I]
- wasmer-gui's native host is built on winit and `objc2-app-kit` (`NSView`, `NSWindow`). [V] `REFS:gui/Cargo.toml:30, 85, 96`. A system video layer would be a sublayer of that view. [I]

## 7. Audio output

- The output units: `kAudioUnitSubType_HALOutput` `'ahal'` (one device, chosen with `kAudioOutputUnitProperty_CurrentDevice`), `kAudioUnitSubType_DefaultOutput` `'def '` (follows the system default device), `kAudioUnitSubType_SystemOutput`, `kAudioUnitSubType_RemoteIO` `'rioc'` (iOS), `kAudioUnitSubType_VoiceProcessingIO` `'vpio'` (echo cancellation). [V] `SDK:AudioToolbox.framework/Headers/AUComponent.h:299-332`
- The model is pull: `kAudioUnitProperty_SetRenderCallback`, and the system calls the callback on its real-time I/O thread with an `AudioTimeStamp` and a frame count. [V] usage at `WK:WebCore/platform/audio/mac/AudioOutputUnitAdaptorMac.cpp:48-66`; real-time constraints [I]
- WebKit's Web Audio destination: `DefaultOutput` on macOS, `RemoteIO` on iOS; the callback reads `timeStamp->mHostTime`. [V] `WK:WebCore/platform/audio/mac/AudioOutputUnitAdaptorMac.cpp:48`; `WK:WebCore/platform/audio/ios/AudioOutputUnitAdaptorIOS.cpp:49`; `WK:WebCore/platform/audio/cocoa/AudioOutputUnitAdaptor.cpp:69`
- Device properties WebKit reads or sets on macOS: `kAudioHardwarePropertyDefaultOutputDevice`, `kAudioDevicePropertyNominalSampleRate`, `kAudioDevicePropertyBufferFrameSize`, `kAudioDevicePropertyBufferFrameSizeRange`, `kAudioDevicePropertyLatency`. [V] `WK:WebCore/platform/audio/mac/AudioSessionMac.mm:55, 159, 193, 420, 479`
- cubeb (Firefox), Rust CoreAudio backend:
  - `HALOutput` on macOS, `RemoteIO` on iOS, `VoiceProcessingIO` when voice processing is requested. [V] https://raw.githubusercontent.com/mozilla-firefox/firefox/main/third_party/rust/cubeb-coreaudio/src/backend/mod.rs lines 1509-1515
  - Defines `SAFE_MIN_LATENCY_FRAMES = 128` and `SAFE_MAX_LATENCY_FRAMES = 512`, and sets `kAudioDevicePropertyBufferFrameSize`. [V] same file, lines 70-71, 1554-1636. That the requested latency is clamped to that range is read from the names. [I]
  - Listens for `kAudioHardwarePropertyDefaultOutputDevice`, `kAudioDevicePropertyDataSource`, `kAudioDevicePropertyDeviceIsAlive` and reinitializes the stream asynchronously (`reinit_async`). [V] same file, lines 4621-4732, 5086
  - Computes output latency in each callback from `mHostTime` versus now, adds `kAudioUnitProperty_Latency`, and reports stream position as frames queued minus total output latency, interpolated. [V] same file, lines 855-856, 4416, 5267-5287
- cpal (Rust), CoreAudio macOS backend:
  - A `DefaultOutput` unit when the stream targets the default device ("auto-reroutes to a new device without rebuilding the stream"), else a pinned `HalOutput`. [V] https://raw.githubusercontent.com/RustAudio/cpal/master/src/host/coreaudio/macos/device.rs lines 66-91, 726-730, 760-761
  - It changes the **device's** physical format / sample rate to the requested one (`set_physical_format`, `set_sample_rate`). [V] same file, lines 715-727
  - Callback timestamp from `args.time_stamp.mHostTime`; latency = device buffer frames + "extra latency frames". [V] same file, lines 636, 757-764. The extra part presumably comes from `kAudioDevicePropertyLatency` and `kAudioDevicePropertySafetyOffset`, which the file imports (lines 25-27). [I]
- Sample-rate negotiation in general: the output unit accepts a client stream format on its input scope and converts to the device format with a built-in `AudioConverter`. [I]
- `mHostTime` is in `mach_absolute_time` units and names the time the first frame of the buffer reaches the device. [I]
- `AVAudioEngine` (macOS 10.10, iOS 8) with `AVAudioSourceNode` (macOS 10.15, iOS 13) is the same pull model with a render block. [V] `SDK:AVFAudio.framework/Headers/AVAudioEngine.h:172-173`; `SDK:AVFAudio.framework/Headers/AVAudioSourceNode.h:59-60`
- `AudioQueue` is a push-buffers API with higher latency that can also decode compressed packets. [I]
- `AVSampleBufferAudioRenderer` is the push model with system-managed scheduling and its device clock as the master timebase (5.1). On macOS it takes a device UID; changing it mid-play may briefly set the rate to 0. [V] `SDK:AVFoundation.framework/Headers/AVSampleBufferAudioRenderer.h:56-69`
- A/V sync options, then: (a) audio unit callback + `mHostTime` + latency, video scheduled against the same host clock; or (b) a synchronizer with an audio renderer, video following its `CMTimebase`. WebKit uses (b) for media elements and the audio unit for Web Audio. [V] sources above
- iOS requires an `AVAudioSession` category and handling of interruptions and route changes. [I]

## 8. Capture (future scope)

`AVCaptureSession` with `AVCaptureDeviceInput` and `AVCaptureVideoDataOutput` / `AVCaptureAudioDataOutput` delivers camera frames as IOSurface-backed `CVPixelBuffer`s and microphone audio as `CMSampleBuffer`s, on a client dispatch queue [I]. Screen and window capture is `ScreenCaptureKit` (`SCStream`): macOS 12.3, Mac Catalyst 18.2, and iOS/tvOS/visionOS 27.0 per the 27.0 SDK [V] `SDK:ScreenCaptureKit.framework/Headers/SCStream.h:474-475`; it can also capture system audio [I]. The outputs are the same buffer types the decoder produces, so a `VideoFrame` handle backed by a `CVPixelBuffer` and an `AudioData` handle cover capture without new frame types [I]. Permissions: camera, microphone and screen recording each need user consent (TCC), usage-description strings, and under the App Sandbox or hardened runtime the `com.apple.security.device.camera` and `com.apple.security.device.audio-input` entitlements [I].

## 9. Sandbox and security

- "The Video Toolbox runs decoders out-of-process in a sandboxed server"; a decoder crash becomes a decode error. Samples built by the client "will not be optimized for transfer over the sandbox RPC". [V] https://developer.apple.com/videos/play/wwdc2020/10090/
- The services exist on this machine: `VTDecoderXPCService.xpc` (bundle id `com.apple.coremedia.videodecoder`, `_SandboxProfile = VTDecoderSandboxProfile`) and `VTEncoderXPCService.xpc`, inside `VideoToolbox.framework/Versions/A/XPCServices/`. [V] PROBE (`ls`, `plutil -p`)
- Not everything is out of process. VideoToolbox exports `VTIsSecTaskEntitledForInProcessH264AndVP9Decode` and `kVTVideoDecoderSpecification_AllowVP9Decode` (private). [V] `/Library/Developer/CommandLineTools/SDKs/MacOSX27.0.sdk/System/Library/Frameworks/VideoToolbox.framework/VideoToolbox.tbd`. Which decoders run in the caller's process for an unentitled app was not determined. [I]
- Building the format description (parsing `avcC`, SPS/PPS, `av1C`) happens in the caller's process. [I]
- A sandboxed caller must be allowed to look the services up. Chromium's GPU-process profile allows `com.apple.coremedia.videodecoder` and `com.apple.coremedia.videoencoder` ("Needed for VideoToolbox usage") plus IOSurface user clients. [V] https://raw.githubusercontent.com/chromium/chromium/main/sandbox/policy/mac/gpu.sb lines 33-35, 48, 64-65. WebKit's GPU-process profile allows the same two services. [V] `WK:WebKit/GPUProcess/mac/com.apple.WebKit.GPUProcess.sb.in:655-657`
- Both browsers call VideoToolbox from a separate, sandboxed GPU process, not from the process that runs page script: Chromium's decoder lives in `media/gpu` and takes a GPU task runner and command-buffer stub; WebKit proxies codecs through `LibWebRTCCodecsProxy` in the GPU process. [V] `CR:video_toolbox_video_decoder.cc:78-84`; `CR:video_toolbox_frame_converter.cc`; `WK:WebKit/GPUProcess/webrtc/LibWebRTCCodecsProxy.h:68-71`
- Nauta today calls VideoToolbox in the launcher process, which is outside the Wasm sandbox; its own notes flag this. [V] `native-media.rs:8-9`; `docs/plans/youtube-playback.md:121-122`
- App Sandbox: no specific entitlement is known to be required for VideoToolbox decode/encode or for audio output; capture needs the entitlements in section 8. [I]

## Implications for the wasmer-media design

1. **The WebCodecs decoder shape maps one-to-one onto VideoToolbox; keep it.** `configure({codec, description, codedWidth, codedHeight, colorSpace, hardwareAcceleration})` is exactly the input of `CMVideoFormatDescriptionCreate` + `SampleDescriptionExtensionAtoms` + the decoder specification (2.1, 2.4). The ABI should carry `description` as the raw ISO-BMFF record bytes (`avcC`, `hvcC`, `vpcC`, `av1C`) and never a parsed structure.
2. **Chunks must be whole access units in container framing.** Length-prefixed NAL units for H.264/HEVC, whole VP9 superframes, whole AV1 temporal units (2.1, 2.3). The host needs Annex B to length-prefixed conversion and in-band parameter-set detection for the "no description" WebCodecs case; the guest should not have to know which the backend wants.
3. **The host reorders; the ABI promises presentation order.** VideoToolbox emits in decode order and every engine adds a reorder queue (2.3). Put the queue in the host (PTS-sorted with depth from the SPS, as Firefox does), so `flush` has WebCodecs semantics and guests stay codec-agnostic. The current device pushes this onto the guest (section 1).
4. **Decode must be asynchronous with explicit back pressure.** Use `kVTDecodeFrame_EnableAsynchronousDecompression`; outputs arrive on a VideoToolbox thread and must not block (2.2). The ABI needs an output queue the guest drains (event or poll), a `decodeQueueSize`-style counter, and a small in-flight bound (Chromium uses 4; WebKit keeps ~133 ms decoded) (2.8). The synchronous `write`-returns-when-decoded protocol should not be carried over.
5. **Frames are host handles, not bytes.** A `VideoFrame` handle should own a retained `CVPixelBuffer`; `copyTo` into guest memory is an explicit, optional operation. This removes the plane upload (~3% of a core at 1080p60) and the guest frame buffers (section 1), and is what all three browsers do (6.1).
6. **wasmer-media needs a companion import in wasmer-webgpu.** Something like "import this media frame as an external texture / as plane textures on this device". On wgpu 29 Metal the building blocks exist (`texture_from_raw`, `create_texture_from_hal`, `create_external_texture` with `Nv12`), and on Dawn `SharedTextureMemoryIOSurface` + multi-planar formats (6.2, 6.3). wasmer-webgpu currently rejects external textures, so this is new work there. Both hosts must live in the same process, or pass the IOSurface by Mach port.
7. **Define frame release in terms of GPU completion.** The decoder's pool recycles an IOSurface as soon as the buffer is released (6.1). `VideoFrame.close()` after import must defer the real release until the GPU work that samples it has completed (use count or retained `CVMetalTexture`, or Dawn's `EndAccess`). This belongs in the ABI contract between the two projects.
8. **Pixel format enum: at least NV12, P010, NV12A, I420, RGBA/BGRA, with range separate.** VideoToolbox natively yields `'420v'`/`'420f'`, `'x420'`/`'xf20'`, `'v0a8'`, and 4:2:2/4:4:4 biplanar (2.5). Do not force a single format: a mismatch inserts a pixel-transfer pass. WebCodecs `VideoPixelFormat` has `NV12` and planar `I420P10` but, as far as recalled, no biplanar 10-bit or NV12-with-alpha name [I]; wasmer-media needs both, and since wgpu's external texture has no P010 the guest will need plane textures plus its own shader for HDR (6.2).
9. **Color space as H.273 code points plus HDR blobs.** CoreVideo converts its string constants to and from the integer code points directly (2.5). Carry `primaries`, `transfer`, `matrix`, `fullRange` as integers, plus optional mastering-display (24 bytes) and content-light-level (4 bytes) payloads. The current "BT.709 if height > 576" guess goes away.
10. **Capability queries are dynamic, per process, and need a registration step.** `isConfigSupported` must call `VTRegisterSupplementalVideoDecoderIfAvailable('vp09')` once at host start (VP9 reads as unsupported before it), then `VTIsHardwareDecodeSupported`, and for certainty try a session create (2.4, 2.7). Report `hardwareAccelerated` back (`UsingHardwareAcceleratedVideoDecoder`). Map `prefer-hardware` to the Require key and `prefer-software` to Enable = false.
11. **Ship a software fallback in the host for VP8/VP9/AV1.** VP8 has no system decoder; VP9 is opt-in and absent on iOS before 26.2; public AV1 is hardware-only (A17 Pro / M3 and later), and the system's software AV1 decoder is behind a private key (2.7). YouTube and TikTok serve VP9/AV1 preferentially, so a bundled libvpx/dav1d path (or an H.264-only answer from `isConfigSupported` that steers the site) is required for older Macs. WebKit makes the same split and additionally refuses software VP9 on battery.
12. **Error model needs a "session lost, send a key frame" signal.** `kVTInvalidSessionErr`, `kVTVideoDecoderMalfunctionErr` and iOS backgrounding kill the session while the stream is fine (2.6). WebCodecs only has a fatal `error`. Either the host keeps the compressed GOP since the last key frame and replays it with `DoNotOutputFrame` into a new session (transparent), or the ABI adds a non-fatal "decoder reset, resume at key frame" event. `kVTVideoDecoderReferenceMissingErr` and single bad frames should be drops, not errors (WebKit, Nauta).
13. **Offer two tiers, and make the second one optional.** Tier A: WebCodecs-like decoders/encoders + frame handles + audio output + a clock. Tier B: a renderer object in the shape of WebKit's `AudioVideoRenderer` (enqueue demuxed samples per track, play/pause/seek/rate, a timebase, a video sink bound to a wasmer-gui window rectangle) backed by `AVSampleBufferDisplayLayer`/`VideoRenderer` + `AVSampleBufferAudioRenderer` + `AVSampleBufferRenderSynchronizer` (5.1). Tier B is the only route to FairPlay, PiP, AirPlay and system HDR tone mapping, and the cheapest in power; Tier A is the only route to video inside the guest's own compositor (CSS transforms, canvas, WebGPU). WebKit on Apple silicon runs Tier A decode feeding a Tier B presenter (5.2), which shows the two compose.
14. **An MSE tier should take demuxed samples, not container bytes, on native.** The only system MSE parser, `AVStreamDataParser`, is private API (5.1). The guest (Nauta already has MP4 parsers in Wasm) or a host-side parser of our own must demux; the Apple backend's unit of work is a `CMSampleBuffer` per sample. If the browser host wants to hand bytes to a real `SourceBuffer`, that asymmetry needs an explicit decision (see open questions).
15. **Audio output is a host-side ring buffer with timestamps, not a guest callback.** CoreAudio pulls on a real-time thread (section 7); a Wasm guest cannot run there. The guest writes PCM (f32) into a host ring; the host's render callback drains it, fills silence on underrun, and counts underruns. The ABI must expose, per query or per event: frames consumed, the host time of the last callback, and output latency, so the guest can run an audio-master clock (cubeb and cpal both derive position from `mHostTime` plus device latency).
16. **Pick the audio rate contract explicitly.** Either the host reports the device rate and the guest resamples (Web Audio `AudioContext.sampleRate` semantics), or the guest picks a rate and the host converts with `AudioConverter`. Do not change the hardware device's rate as cpal does; that affects other apps. Device changes should be invisible by default (a `DefaultOutput` unit follows the default device; explicit devices need the three listeners cubeb installs) and surfaced as an event with the new rate and latency.
17. **Audio decode config mirrors WebCodecs `AudioDecoderConfig`.** `codec`, `sampleRate`, `numberOfChannels`, `description` (AudioSpecificConfig, `OpusHead`, FLAC STREAMINFO, Vorbis headers) map onto `AudioConverter` + magic cookie (section 4). The host should apply Opus pre-skip (WebKit does, through `PrimeInfo`) and document that AAC priming is left to the container's edit list. On macOS the host must register the Opus/Vorbis component factories the way WebKit does, or bundle libopus.
18. **Encoder scope on Apple is H.264 and HEVC.** No public AV1/VP9/VP8 encoder (section 3). The config table in section 3 is the mapping; `isConfigSupported` must answer false for the rest unless a software encoder is bundled. Encoder creation can fail transiently (`kVTVideoEncoderNotAvailableNowErr`); retry before reporting.
19. **Treat the media host as an attack surface.** Bitstreams come from web pages. VideoToolbox parses most of it in a sandboxed XPC service, but config parsing and some decoders are in-process (section 9). The host should bounds-check every config record (as `parameter_sets` does today), cap dimensions and in-flight frames per guest, and the design should allow moving the media host out of the launcher process later, as both browsers do with a GPU process. Embedders that sandbox the host need `com.apple.coremedia.videodecoder`/`videoencoder` lookups allowed.
20. **Lifecycle events are part of the ABI for iOS.** Decoder resources are revoked in the background and the audio session can be interrupted (2.6, 7). A guest-visible suspend/resume (or the transparent recovery of item 12) must exist before an iOS host does.

## Open questions

1. Can a third-party process decode AV1 in software through VideoToolbox on a Mac without AV1 hardware (M1/M2, Intel), on macOS 26 or 27? The bundle and private keys exist (2.7); the public behavior of `VTDecompressionSessionCreate('av01')` there was not tested. Which OS first shipped `AV1DecoderSW.bundle`?
2. What does `kVTDecodeFrame_EnableTemporalProcessing` actually do to output order for H.264/HEVC with B-frames? WebKit sets it and still reorders.
3. How many concurrent hardware decode and encode sessions does each Apple chip allow per process and system-wide (a YouTube page with previews, or several tabs)? Nothing is documented.
4. Does the wgpu chain in 6.2 work end to end: do `create_texture_from_hal` textures created from IOSurface planes pass wgpu-core validation with `TEXTURE_BINDING` usage, does `create_external_texture(Nv12)` sample them correctly with the right matrix and range, and who keeps the IOSurface alive? The open Firefox color bug suggests the color path needs testing.
5. 10-bit and HDR: wgpu 29 external textures have no P010 format. Is sampling `R16Unorm`/`Rg16Unorm` plane textures plus a guest shader enough, and how does the swap chain present HDR (`CAMetalLayer` EDR, color space) through wasmer-webgpu/wasmer-gui? Not researched here.
6. Where does video composite in Tier B on macOS: can a system `AVSampleBufferDisplayLayer` be placed under or over the guest's wgpu surface inside a winit `NSView` with correct z-order and clipping, and is `AVSampleBufferVideoRenderer` usable without a layer (WebKit's `addVideoTarget:` use is staging API behind `ENABLE(LINEAR_MEDIA_PLAYER)`)?
7. Is DRM in scope? FairPlay requires Tier B plus an Apple-issued deployment package; Widevine does not exist on Apple system frameworks.
8. Should the MSE-level API take container bytes (so the browser host can use a real `SourceBuffer` and the native host needs its own fMP4/WebM demuxer) or demuxed samples (so the browser host must use WebCodecs and its own buffering)? Apple offers no public parser either way.
9. Sample hand-off cost: Apple says client-built samples are not optimized for the decoder's RPC boundary. What is the copy overhead at 4K60, and can a `CMBlockBuffer` reference guest linear memory safely (memory growth can move it), or is one host copy per sample unavoidable?
10. Audio: does `AudioConverterNew` with `kAudioFormatOpus` work in an ordinary process without WebKit's manual component registration? Are AC-3/E-AC-3 decoders available to third parties on both macOS and iOS? What is the AAC cookie format `AudioConverter` expects from a raw AudioSpecificConfig?
11. Which decoders run in the caller's process versus `VTDecoderXPCService` for an unentitled app (the `VTIsSecTaskEntitledForInProcessH264AndVP9Decode` symbol implies a split)? This decides how much an out-of-process media host buys.
12. Hardware AV1 encode on newer Apple chips: sources conflict; only "none on M5 Max / macOS 27.0 through the public encoder list" is established.
