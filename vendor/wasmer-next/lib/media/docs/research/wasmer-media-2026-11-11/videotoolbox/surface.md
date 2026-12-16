# VideoToolbox, header by header, mapped to the wasmer-media API

Research date: 2026-11-11. Second pass over the Apple backend; the first pass is
`docs/research/wasmer-media-2026-11-11/apple.md`.
This pass read all 34 headers of `VideoToolbox.framework` (plus the `.apinotes`, the module map and
the Swift interface) end to end, read the parts of CoreMedia and CoreVideo that the VideoToolbox API
takes or returns, and ran seven probes to replace inference with observation.

## 0. Tags, sources, probes

**Tags.**

- **[V-run]**: observed in a probe on this machine. Holds for **macOS 27.0 (build 26A428), Apple M5 Max** only.
- **[V-hdr]**: read in an SDK header, cited `File.h:line`.
- **[I]**: inferred or from memory. Not checked.

**Header roots.** `VT:` = `/Library/Developer/CommandLineTools/SDKs/MacOSX27.0.sdk/System/Library/Frameworks/VideoToolbox.framework/Headers/`,
`CM:` = `.../CoreMedia.framework/Headers/`, `CV:` = `.../CoreVideo.framework/Headers/`. A bare file name such as
`VTErrors.h:38` is under `VT:`.

**Quoted probe output** is verbatim from the logs [UNSUPPORTED, see Verification]; `...` marks text cut from a line, and timing-dependent counts
(for example "24/30") vary by a few between runs. Other research probes were running on this machine at the same
time, so every millisecond figure is indicative, not a benchmark.

**The "WebCodecs field" columns are [I]**: they are written from memory of the WebCodecs specification, which the
sibling report `webcodecs.md` covers. No web request was made for this report.

**Probes.** Sources: `docs/research/wasmer-media-2026-11-11/videotoolbox/probes/surface/`.
Build outputs and logs: `$SCRATCH/vt/surface/`
(logs in `out/`). Test streams are produced by `VTCompressionSession` itself (1280x720, 30 frames,
`AllowFrameReordering = true`); there is no ffmpeg here.

| Probe | What it settles |
|---|---|
| `gen_keys.py` | Extracts all 328 exported `kVT...` constants from the property headers with line and availability; feeds `p1_props` and the tables in section 3 |
| `p1_props.m` | `VTSessionCopySupportedPropertyDictionary` for 9 decode sessions, 6 encode sessions and a pixel transfer session, compared against every header key; encoder list; presets |
| `p1b_rotation_props_crash.m` | One call that aborts the process (section 1.2) |
| `p1c_hdr_encode_tags.m` | HEVC Main10 HLG encode with and without colour tags on the source buffers |
| `p2_decode_api.m` | Decode: output order, threads, flags, block-buffer lifetime, black buffer, format acceptance, attachments, error codes |
| `p3_transfer.m` | `VTPixelTransferSession` format matrix and cost, colour matrix, scaling modes; `VTPixelRotationSession` |
| `p4_frameproc.m` | The seven `VTFrameProcessor` processors, `VTMotionEstimationSession`, `VTHDRPerFrameMetadataGenerationSession` |
| `p5_encode_api.m` | Encode: pool, prepare, output timing, output sample shape, odd inputs, multi-pass |

Exact build and run (this is `run_all.sh`). Measured wall time per probe on a later run: `p1_props` 1.0 s, `p1c` 0.4 s,
`p2_decode_api` 1.4 s, `p3_transfer` 1.4 s, `p4_frameproc` 3.9 s, `p5_encode_api` 6.4 s. The first `p4_frameproc` run
took about 13 s (the sum of the session starts it printed, one of them 10.6 s).

```
P=docs/research/wasmer-media-2026-11-11/videotoolbox/probes/surface
S=$SCRATCH/vt/surface
sh $P/run_all.sh $S
# which is, per probe:
python3 -I $P/gen_keys.py /Library/Developer/CommandLineTools/SDKs/MacOSX27.0.sdk/System/Library/Frameworks/VideoToolbox.framework/Headers $S/gen
clang -fobjc-arc -O1 -Wall -Wno-unused-parameter -I$S/gen -I$P $P/p2_decode_api.m -o $S/p2_decode_api \
  -framework Foundation -framework VideoToolbox -framework CoreMedia -framework CoreVideo -framework CoreFoundation
(cd $S && ./p2_decode_api > out/p2_decode_api.log 2>&1)
# p3_transfer adds -framework CoreGraphics, p4_frameproc adds -framework Metal, p1_props takes $S/out as its argument
```

**One unintended side effect, disclosed.** The first run of `p4_frameproc` (12:39) printed
`configurationModelStatus=0 (DownloadRequired), configurationModelPercentageAvailable=0.00` for
`VTSuperResolutionScaler`. The scripted rerun eight minutes later printed
`configurationModelStatus=2 (Ready), configurationModelPercentageAvailable=1.00`. The probe never calls
`downloadConfigurationModelWithCompletionHandler:`, and no other file in the shared scratch area or in the probes
tree references that class (`grep -rlI`). So the OS very likely downloaded the model as a side effect of the probe instantiating the configuration
or starting the neighbouring processors [I]. That is a system change the probe rules did not allow. The probe now
instantiates that configuration only when `VT_PROBE_TOUCH_SUPERRES=1` is set. The design consequence is in
section 1.3.

## 1. Inventory of the framework

The 34 headers declare 78 exported C functions, 328 exported `kVT...` constants, and the Objective-C `VTFrameProcessor` family [V-hdr, counted by `gen_keys.py` and a regular expression over `VT_EXPORT` declarations].
No header mentions `CMTimebase`, `CMClock`, `CMBufferQueue`, `CVMetalTextureCache` or any Metal texture type
(only `VTFrameProcessor` takes an `MTLCommandBuffer`): VideoToolbox has no clock, no queue and no GPU import of its
own [V-hdr, `grep` over `VT:`].

Verdicts: **v0** = needed for the first version, **later** = useful later, **no** = irrelevant to wasmer-media.

| Header | What it is for | Key functions / types | Since (macOS / iOS) | Verdict |
|---|---|---|---|---|
| `VideoToolbox.h` | Umbrella. RAW processing and the professional-workflow header are included only on macOS and Mac Catalyst (`:21-25`) | none | | no (bindings include per header) |
| `VTBase.h` | `VTInt32Point`, `VTInt32Size`, an availability macro (`:31-39`) | none | | no |
| `VTErrors.h` | 45 error constants, `VTDecodeFrameFlags`, `VTDecodeInfoFlags`, `VTEncodeInfoFlags` | section 4 | 10.8 / 8.0 | **v0**: the error model |
| `VTSession.h` | Property access common to every session type | `VTSessionCopySupportedPropertyDictionary`, `VTSessionSetProperty`, `VTSessionCopyProperty`, `VTSessionSetProperties`, `VTSessionCopySerializableProperties` (`:52, 82, 112, 126, 140`) | 10.8 / 8.0 | **v0**: every configure path uses it |
| `VTDecompressionSession.h` | Video decode | 15 functions, section 2.1 | 10.8 / 8.0; multi-image 14.0 / 17.0; `...WithOptions` 15.0 / 18.0 | **v0** |
| `VTDecompressionProperties.h` | Decoder properties and specification keys | 30 property keys, 4 specification keys, 2 per-frame option keys, section 3.1 | per key | **v0** |
| `VTCompressionSession.h` | Video encode | 14 functions, section 2.2 | 10.8 / 8.0; multi-pass 10.10 / 8.0; multi-image 14.0 / 17.0 | **v0** (encoders are in scope) |
| `VTCompressionProperties.h` | Encoder properties, profile/level names, per-frame options, presets | 84 property keys, 5 specification keys, 4 per-frame keys, section 3.2 | per key | **v0** |
| `VTVideoEncoderList.h` | Encoder enumeration | `VTCopyVideoEncoderList` (`:30`), `VTCopySupportedPropertyDictionaryForEncoder` (`:60`), 12 per-encoder keys (`:39-50`) | 10.8 / 8.0; the second 10.13 / 11.0 | **v0**: the only capability query that needs no session |
| `VTUtilities.h` | Odd jobs | `VTRegisterSupplementalVideoDecoderIfAvailable` (`:61`), `VTCreateCGImageFromCVPixelBuffer` (`:45`), `VTCopyVideoDecoderExtensionProperties` (`:73`), `VTCopyRAWProcessorExtensionProperties` (`:85`) | 11.0 / 26.2; 10.11 / 9.0; 15.0 macOS only | **v0** for the VP9 registration; the rest no |
| `VTPixelTransferSession.h` | Copy, scale and convert between two `CVPixelBuffer`s | `VTPixelTransferSessionCreate` (`:59`), `...TransferImage` (`:105`), `...Invalidate` (`:76`) | 10.8 / **16.0** | **v0**: `copyTo` with conversion, CPU fallback, wrapping guest pixels for the encoder (section 1.1) |
| `VTPixelTransferProperties.h` | Its properties | `ScalingMode` (4 modes), `DestinationCleanAperture`, `DestinationPixelAspectRatio`, `DownsamplingMode`, `DestinationColorPrimaries`, `...TransferFunction`, `...ICCProfile`, `...YCbCrMatrix`, `RealTime` (`:79-220`) | 10.8 / 9.0; `RealTime` 10.15 / 13.0 | **v0** |
| `VTPixelRotationSession.h` | Rotate a pixel buffer into another | `VTPixelRotationSessionCreate` (`:51`), `...RotateImage` (`:97`) | 13.0 / 16.0 | later (section 1.2) |
| `VTPixelRotationProperties.h` | Its properties | `Rotation` (0, CW90, 180, CCW90), `FlipHorizontalOrientation`, `FlipVerticalOrientation` (`:38-65`) | 13.0 / 16.0 | later |
| `VTFrameProcessor.h` | One Objective-C class running an ML or signal-processing effect per frame | `VTFrameProcessor`: `startSessionWithConfiguration:error:`, `processWithParameters:error:`, async and per-frame-output variants, `processWithCommandBuffer:parameters:`, `endSession` (`:48-126`) | 15.4 / 26.0 | later, behind a host feature flag (section 1.3) |
| `VTFrameProcessorConfiguration.h` | Protocol each effect's configuration implements | `isSupported`, `frameSupportedPixelFormats`, `sourcePixelBufferAttributes`, `destinationPixelBufferAttributes`, optional `nextFrameCount`, `previousFrameCount`, `maximumDimensions`, `minimumDimensions` (`:28-60`) | 15.4 / 26.0 | later |
| `VTFrameProcessorParameters.h` | Protocol for per-call parameters | `sourceFrame`, optional `destinationFrame`, `destinationFrames` (`:26-39`) | 15.4 / 26.0 | later |
| `VTFrameProcessorFrame.h` | Wrappers | `VTFrameProcessorFrame` (pixel buffer + PTS; **must be IOSurface-backed**, `:31-34`), `VTFrameProcessorOpticalFlow` | 15.4 / 26.0 | later |
| `VTFrameProcessorErrors.h` | `VTFrameProcessorErrorDomain`, 14 codes -19730..-19743, including `AssetDownloadFailed` (`:27-56`) | | 15.4 / 26.0 | later |
| `VTFrameProcessor_SuperResolutionScaler.h` | ML upscaling, quality-oriented | `VTSuperResolutionScalerConfiguration`, `...Parameters` | 26.0 / 26.0, no tvOS or visionOS | later, flag; **needs a model download** |
| `VTFrameProcessor_LowLatencySuperResolutionScaler.h` | ML upscaling for real time | `VTLowLatencySuperResolutionScalerConfiguration`, `...Parameters` | 26.0 / 26.0 | later, flag; the one with a plausible playback use |
| `VTFrameProcessor_LowLatencyFrameInterpolation.h` | Real-time frame interpolation, optionally with 2x upscaling | `VTLowLatencyFrameInterpolationConfiguration`, `...Parameters` | 26.0 / 26.0 | later, flag |
| `VTFrameProcessor_FrameRateConversion.h` | Offline-quality frame interpolation | `VTFrameRateConversionConfiguration`, `...Parameters` | 15.4 / 26.0, no tvOS or visionOS | no |
| `VTFrameProcessor_MotionBlur.h` | Synthetic motion blur | `VTMotionBlurConfiguration`, `...Parameters` | 15.4 / 26.0, no tvOS or visionOS | no |
| `VTFrameProcessor_OpticalFlow.h` | Dense optical flow between two frames | `VTOpticalFlowConfiguration`, `...Parameters` | 15.4 / 26.0, no tvOS or visionOS | no |
| `VTFrameProcessor_TemporalNoiseFilter.h` | Temporal denoise | `VTTemporalNoiseFilterConfiguration`, `...Parameters` | 26.0 / 26.0, no visionOS or tvOS | no (accepts only compressed pixel formats here) |
| `VTFrameSilo.h` | On-disk store of compressed samples across encode passes | `VTFrameSiloCreate`, `...AddSampleBuffer`, `...SetTimeRangesForNextPass`, `...GetProgressOfCurrentPass`, `...CallFunctionForEachSampleBuffer`, `...CallBlockForEachSampleBuffer` (`:66-163`) | 10.10 / 8.0 | no in v0; later for offline export |
| `VTMultiPassStorage.h` | Encoder-private per-frame data for multi-pass | `VTMultiPassStorageCreate` (`:61`), `VTMultiPassStorageClose` (`:85`), `kVTMultiPassStorageCreationOption_DoNotDelete` | 10.10 / 8.0 | no in v0; later |
| `VTHDRPerFrameMetadataGenerationSession.h` | Analyse a pixel buffer and attach Dolby Vision per-frame metadata | `...Create` (`:83`), `...AttachMetadata` (`:101`) | 15.0 / 18.0 | no |
| `VTMotionEstimationSession.h` | Block motion vectors between two buffers | `...Create` (`:75`), `...EstimateMotionVectors` (`:146`), `...CompleteFrames` (`:159`) | 26.0 / 26.0 | no |
| `VTMotionEstimationSessionProperties.h` | Its creation options: `MotionVectorSize` (4 or 16), `UseMultiPassSearch`, `Label` (`:39-59`) | | 26.0 / 26.0 | no |
| `VTRAWProcessingSession.h` | Develop camera RAW frames from a decoder | `...Create` (`:75`), `...ProcessFrame` (`:163`), `...CopyProcessingParameters`, `...SetProcessingParameters`, 21 parameter keys | 15.0, **macOS only** | no |
| `VTRAWProcessingProperties.h` | `MetalDeviceRegistryID`, `OutputColorAttachments`, `MetadataForSidecarFile` (`:49-68`) | | 15.0 / 26.0, macOS only | no |
| `VTProfessionalVideoWorkflow.h` | Opt in to Media Extension and pro codecs | `VTRegisterProfessionalVideoWorkflowVideoDecoders` (`:28`), `...VideoEncoders` (`:35`) | 10.9 / 10.10, **macOS only** | **no, and must not be called**: see below |
| `VideoToolbox.apinotes` | Swift names for 43 C functions, Swift 4 compatibility names | | | no (a Rust host binds the C symbols) |
| `Modules/module.modulemap`, `VideoToolbox.swiftmodule/*.swiftinterface` | Module map; Swift-only overlays: an `AsyncSequence` `process(parameters:)`, a class `VTHDRPerFrameMetadataGenerationSession`, typed RAW parameters, Swift overloads of `VTDecompressionSessionCreate` / `DecodeFrame` | | | no |

Two header statements that bind the design:

- `VTRegisterProfessionalVideoWorkflowVideoDecoders`: "It is not recommended for network-facing applications such as
  web browsers, messaging clients, mail clients, etc." [V-hdr] `VTProfessionalVideoWorkflow.h:26`. The host runs
  bitstreams from web pages, so it must not make this call. FFmpeg makes it (`apple.md` 2.7); the host should not copy that.
- `VTRegisterSupplementalVideoDecoderIfAvailable`: supplemental decoders "will not work in applications which have not
  performed this opt in" [V-hdr] `VTUtilities.h:59`. The same comment names a function that does not exist
  (`VTIsHardwareDecodeAvailable`, `:58`); the real one is `VTIsHardwareDecodeSupported`.

### 1.1 VTPixelTransferSession: yes for `copyTo` with conversion, yes for the CPU fallback, with three rules

What the header says [V-hdr]:

- "A pixel transfer session supports the copying and/or conversion of images from source CVPixelBuffers to
  destination CVPixelBuffers." `VTPixelTransferSession.h:34-35`
- Default behaviour: "the full width and height of sourceBuffer are scaled to the full width and height of
  destinationBuffer"; destination attachments are replaced with ones describing the result.
  `VTPixelTransferSession.h:89-93`
- It is synchronous: one function, an `OSStatus`, no callback. `VTPixelTransferSession.h:104-109`
- iOS availability is 16.0 for the session functions although the property keys say 9.0.
  `VTPixelTransferSession.h:44, 61`; `VTPixelTransferProperties.h:79`
- Setting any destination colour property "may lead to performance degradation, as a color matching operation may
  need to be performed". `VTPixelTransferProperties.h:170-172`

What the probe adds (`p3_transfer`, 1920x1080; "caller" = destination `CVPixelBuffer` wrapped around `malloc` memory with
`CVPixelBufferCreateWithBytes` / `CVPixelBufferCreateWithPlanarBytes`; timing alternates two different source frames) [V-run]:

```
  NV12 video                     '420v' -> '420v' 1920x1080 IOSurface status=0      first=  2.03 ms  steady= 0.55 ms  wrote-pixels=yes tracks-source=yes
  I420                           '420v' -> 'y420' 1920x1080 IOSurface status=0      first=  0.75 ms  steady= 0.14 ms  wrote-pixels=yes tracks-source=yes
  BGRA                           '420v' -> 'BGRA' 1920x1080 IOSurface status=0      first=  1.31 ms  steady= 0.60 ms  wrote-pixels=yes tracks-source=yes
  RGBA                           '420v' -> 'RGBA' 1920x1080 IOSurface  destination buffer create failed: -6680
  ARGB                           '420v' -> '??? ' 1920x1080 IOSurface status=0      first= 74.58 ms  steady= 0.24 ms  wrote-pixels=yes tracks-source=yes
  RGBA f16                       '420v' -> 'RGhA' 1920x1080 IOSurface status=0      first= 34.88 ms  steady= 0.40 ms  wrote-pixels=yes tracks-source=yes
  NV12 video                     '420v' -> '420v' 1920x1080 caller    status=0      first=  0.37 ms  steady= 0.06 ms  wrote-pixels=yes tracks-source=yes
  NV12 full                      '420v' -> '420f' 1920x1080 caller    status=0      first=  0.92 ms  steady= 0.75 ms  wrote-pixels=yes tracks-source=yes
  I420                           '420v' -> 'y420' 1920x1080 caller    status=0      first=  0.37 ms  steady= 0.16 ms  wrote-pixels=yes tracks-source=yes
  P010                           '420v' -> 'x420' 1920x1080 caller    status=0      first=  1.23 ms  steady= 0.70 ms  wrote-pixels=yes tracks-source=yes
  BGRA                           '420v' -> 'BGRA' 1920x1080 caller    status=0      first=  0.94 ms  steady= 0.23 ms  wrote-pixels=yes tracks-source=yes
  P010 -> BGRA                   'x420' -> 'BGRA' 1920x1080 caller    status=0      first=  0.38 ms  steady= 0.19 ms  wrote-pixels=yes tracks-source=yes
  P010 -> I420 (8-bit)           'x420' -> 'y420' 1920x1080 caller    status=0      first=  0.95 ms  steady= 0.72 ms  wrote-pixels=yes tracks-source=yes
  NV12 1080p -> 720p             '420v' -> '420v' 1280x720  IOSurface status=0      first=  1.11 ms  steady= 0.65 ms  wrote-pixels=yes tracks-source=yes
  NV12 1080p -> 2160p            '420v' -> '420v' 3840x2160 IOSurface status=0      first=  2.81 ms  steady= 1.91 ms  wrote-pixels=yes tracks-source=yes
  I420 caller -> NV12            'y420' -> '420v' 1920x1080 IOSurface status=0      first=  0.54 ms  steady= 0.21 ms  wrote-pixels=yes tracks-source=n/a
  BGRA caller -> NV12            'BGRA' -> '420v' 1920x1080 IOSurface status=0      first=  0.56 ms  steady= 0.27 ms  wrote-pixels=yes tracks-source=n/a
  release callbacks fired when the wrapping CVPixelBuffers were released: 2 of 2
  reference: lock + per-row memcpy of the NV12 planes to malloc memory: 0.048 ms per 1080p frame (sink 8447)
```

Read as:

- It writes straight into caller-owned memory, for every format WebCodecs `copyTo` needs: NV12, I420, P010, BGRA.
  A same-format copy costs what a `memcpy` costs (0.06 ms against 0.048 ms). Conversion of a 1080p frame costs
  0.14 to 0.75 ms on one core. [REFUTED, see Verification] [V-run]
- It reads from caller-owned memory too (`I420 caller -> NV12`, 0.21 ms), which is the `new VideoFrame(buffer)` then
  `encode()` path. [V-run]
- CoreVideo will not create a `kCVPixelFormatType_32RGBA` buffer at all (`-6680`, both IOSurface and caller memory).
  WebCodecs `RGBA`/`RGBX` output therefore needs a BGRA transfer plus a channel swap in the host, or vImage. [V-run]
- The first call for a new format pair can cost 35 to 75 ms (`ARGB`, `RGhA`). [UNSUPPORTED, see Verification] [V-run]
- Scaling is the default behaviour and is cheap (1080p to 2160p NV12 in 1.9 ms). [V-run]

Colour [V-run]:

```
  source tagged 709      1920x1080 status=0  src YUV=(184,156,155)  got RGB=(244,175,255)  BT.709 predicts (243,175,254)  BT.601 predicts (238,162,252)  dst matrix tag=ITU_R_709_2 primaries tag=ITU_R_709_2
  source tagged 601      1920x1080 status=0  src YUV=(184,156,155)  got RGB=(239,163,252)  BT.709 predicts (243,175,254)  BT.601 predicts (238,162,252)  dst matrix tag=ITU_R_601_4 primaries tag=ITU_R_709_2
  source untagged 1080p  1920x1080 status=0  src YUV=(184,156,155)  got RGB=(244,175,255)  BT.709 predicts (243,175,254)  BT.601 predicts (238,162,252)  dst matrix tag=(none) primaries tag=(none)
  source untagged 480p   640x480 status=0  src YUV=(167,148,149)  got RGB=(215,162,219)  BT.709 predicts (213,160,218)  BT.601 predicts (209,151,216)  dst matrix tag=(none) primaries tag=(none)
  DestinationYCbCrMatrix=601 (set=0): NV12(709)->NV12 status=0, 0.54 ms, samples changed vs plain copy: 393790 of 444342 checked, dst matrix tag=ITU_R_601_4
  DestinationColorPrimaries=P3_D65 (set=0): NV12(709)->NV12 status=0, 0.27 ms, samples changed: 0 of 444342 checked
```

- The `kCVImageBufferYCbCrMatrixKey` attachment on the source decides the YCbCr to RGB matrix. An untagged source
  is converted with BT.709 at both 1080p and 480p. So the host must tag every source buffer; it cannot rely on a
  size-based guess here.
- `DestinationYCbCrMatrix` re-matrixes YCbCr to YCbCr. `DestinationColorPrimaries = P3_D65` was accepted and changed
  no sample in a YCbCr to YCbCr transfer; gamut conversion through this path is **untested beyond that one case**.

Scaling modes [V-run]:

```
  ScalingMode=Letterbox                  dst=IOSurface set=0 transfer(1920x1080 -> 1000x1000)=0  black rows in column 500:  438  pixel(500,10)=(0,0,0) pixel(500,500)=(117,118,117)  cleanRect=1000x1000@0,0  PAR=(none)
  ScalingMode=Trim                       dst=IOSurface set=0 transfer(1920x1080 -> 1000x1000)=0  black rows in column 500:    0  pixel(500,10)=(60,134,117) pixel(500,500)=(117,117,117)  cleanRect=1000x1000@0,0  PAR=(none)
  one session, mode changed between transfers (expect 0 / 0 / 438 / 0 / 438 / 0 black rows): (default)=0 Normal=0 Letterbox=0 Normal=0 Letterbox=0 (reset to NULL)=0
  ScalingMode=Letterbox set on the already-used session: set=0 transfer=0 black rows in column 500: 438 (438 expected if honoured); property reads back as Letterbox
```

- A fresh session honours `Letterbox` (438 black rows = 1000 - 562). A session that has already transferred the
  same source and destination geometry **ignores a later change of `ScalingMode`**, although the property reads back
  with the new value. The last line shows the mode being honoured on an old session for a geometry it had not seen.
  Rule: one transfer session per (scaling mode, geometry) combination; treat a session as immutable after first use.

The session's own supported-property dictionary lists 11 keys; the header's `DestinationICCProfile` and `RealTime`
are not among them, and four keys with no public constant are (`CVImageBufferICCProfile`, `DestinationRectangle`,
`Label`, `SourceCropRectangle`) [V-run, `props_pixel_transfer.txt`]. The public way to crop is the source's clean
aperture attachment plus `kVTScalingMode_CropSourceToCleanAperture` [V-hdr] `VTPixelTransferProperties.h:93-100`;
the private rectangle keys should not be used.

**Verdict.** `VideoFrame.copyTo(dest, {format, rect, colorSpace})` on Apple is: wrap the destination range in a
`CVPixelBuffer` (`CVPixelBufferCreateWithBytes` for packed formats, `...WithPlanarBytes` for planar, both take a release
callback [V-hdr] `CV:CVPixelBuffer.h:404-470`), run one `VTPixelTransferSessionTransferImage`, release. The same call
is the GPU-less presentation fallback (decoded NV12 or P010 to BGRA in guest memory, 0.2 ms per 1080p frame) and the
way to turn guest pixels into an encoder-ready IOSurface. Three rules: tag sources with a matrix; keep sessions
immutable; `RGBA` byte order is not available from CoreVideo. The destination wrapper lives only for the duration of
the call, so guest memory is not referenced afterwards (release callbacks fired "2 of 2").

Because `VTDecompressionSession` inserts this same conversion when asked for a non-native output
(`PixelBufferPoolIsShared=false`, section 2.1), the host should never request converted decoder output; it should
decode native and convert on demand.

### 1.2 VTPixelRotationSession

Header [V-hdr]: rotate by 0, CW90, 180 or CCW90 and optionally flip, "true will apply a horizontal flip after the
rotation" (`VTPixelRotationProperties.h:34, 50`). "For 90 and 270 degree rotations, the width and height of
destinationBuffer must be the inverse of sourceBuffer" (`VTPixelRotationSession.h:80-82`). macOS 13 / iOS 16.

Probe [V-run]:

```
  CW90                   dst 1080x1920 status=0      first=  1.05 ms steady= 0.56 ms  top-left marker now at: top-right
  180                    dst 1920x1080 status=0      first=  0.82 ms steady= 0.53 ms  top-left marker now at: bottom-right
  CCW90                  dst 1080x1920 status=0      first=  0.88 ms steady= 0.55 ms  top-left marker now at: bottom-left
  0 + flipH              dst 1920x1080 status=0      first=  0.83 ms steady= 0.55 ms  top-left marker now at: top-right
  0 + flipV              dst 1920x1080 status=0      first=  0.95 ms steady= 0.46 ms  top-left marker now at: bottom-left
  CW90 wrong dst size    dst 1920x1080 status=0      first=  1.00 ms steady= 0.64 ms  top-left marker now at: top-right
  CW90 -> BGRA           dst 1080x1920 status=0      first=  0.98 ms steady= 0.68 ms  top-left marker now at: -
  CW90 scaled dst        dst  540x960  status=0      first=  0.66 ms steady= 0.45 ms  top-left marker now at: top-right
    set (transfer key) ScalingMode=Letterbox -> -12900
```

- It also converts format (to BGRA) and scales in the same call. A destination of the "wrong" size is not an error:
  the rotated image is stretched into it.
- It does not accept pixel-transfer properties (`-12900`).
- **Crash.** `VTSessionCopySupportedPropertyDictionary` on a rotation session aborts the process:
  `create 0 0x104a8e110` then exit status 134; `lldb` shows `__stack_chk_fail` under
  `VideoToolbox VTPixelRotationSessionCopySupportedPropertyDictionary + 796` [V-run, `p1b_rotation_props_crash.m`].
  The host must never call the generic property enumeration on this session type.

Use for wasmer-media: WebCodecs `VideoFrame` carries `rotation` and `flip` as metadata, and a decoder never rotates
pixels. The session is only needed when `copyTo` or an encoder must bake the orientation in. That is not v0.

### 1.3 VTFrameProcessor and its seven processors

Model [V-hdr]: one Objective-C class; `startSessionWithConfiguration:` with an effect-specific configuration object,
one `processWithParameters:` per frame with caller-allocated destination buffers, `endSession`
(`VTFrameProcessor.h:40-46, 59-126`). Frames must be IOSurface-backed (`VTFrameProcessorFrame.h:31`). "you must not
modify input and output buffers (including attachments) before the function returns or the system receives the
callback" (`VTFrameProcessor.h:45-46`). This is Objective-C API: a Rust host needs `objc2` bindings, not plain C FFI.

| Processor | Header availability | Limits from the header | `isSupported` here | Source / destination format here | Session start | Per frame (steady) |
|---|---|---|---|---|---|---|
| Low-latency super resolution | macOS 26, iOS 26, tvOS 26, visionOS 26 | "ML model loading may take longer than a frame time" (`:31-33`) | 1 | `420v` / `420v`; factors 1.5, 2, 4; max 1280x1280; 1920x1080 input: no factor | 253 ms first run, 33 ms second | 2.2 ms (960x540 x2) |
| Low-latency frame interpolation | same | spatial mode: only 2x and one frame at phase 0.5 (`:63-64`) | 1 | `420v` / `420v`; max 1920 and 2073600 pixels at factor 1; 640 and 230400 pixels at factor 2 | 483 ms first, 14 ms second | 3.3 ms (1280x720, 1 frame) |
| Temporal noise filter | macOS 26, iOS 26; no visionOS, tvOS | references from `previousFrameCount` / `nextFrameCount` | 1 | only lossless and lossy **compressed** formats (`&8v0`, `-8v0`, `/8v0`, `\|8v0`, ...); `420v` rejected, configuration init returns nil | not started | untested |
| Frame rate conversion | macOS 15.4, iOS 26; no tvOS, visionOS | max 8192x4320 macOS, 4096x2160 iOS (`:82-83`) | 1 | `RGhA` (64-bit half float) / `RGhA` | **10580 ms** first, 813 ms second | 16 to 20 ms (1280x720) |
| Optical flow | same | same maximum (`:73-74`) | 1 | `RGhA` / `2C0h` at 320x180 | 306 ms | 10 to 12 ms (1280x720) |
| Motion blur | same | same maximum; strength 1..100 (`:154`) | 1 | `RGhA` / `RGhA` | 656 ms | 12 ms (1280x720) |
| Super resolution scaler | macOS 26, iOS 26; no tvOS, visionOS | video input max 1920x1080 on macOS, 1440x1080 on iOS (`:96-101`); model must be downloaded (`:78-83`) | 1 | `RGhA` / `RGhA`; factor 4 only | 6243 ms (after the model appeared) | first frame 2546 ms, then 53 ms (960x540 to 3840x2160) |

All numbers in the last four columns are [V-run] from `p4_frameproc` (two runs; `out/p4_frameproc.log` and
`out/p4_frameproc_run2.log`). Verbatim, first run:

```
[1] VTLowLatencySuperResolutionScaler: isSupported=1
    maximumDimensions=1280x1280 minimumDimensions=96x96 supportedScaleFactors=[1.5,2,4]
    supportedScaleFactorsForFrameWidth:1280 frameHeight:720 = [1.5]
    supportedScaleFactorsForFrameWidth:1920 frameHeight:1080 = []
    960x540 x2.0: startSession -> OK in 253.0 ms
    960x540 x2.0: 20 frames processed; first 3.2 ms, steady 2.20 ms/frame; process RSS 32 -> 39 MB
    1280x720, 1 interpolated frame: startSession -> OK in 482.9 ms
    1280x720, 1 interpolated frame: 12 frames processed; first 3.9 ms, steady 3.31 ms/frame; process RSS 39 -> 40 MB
    supportedSourcePixelFormats=[&8v0,&8f0,&xv0,&xf0,-8v0,-8f0,-xv0,-xf0,/8v0,/8f0,/xv0,/xf0,|8v0,|8f0,|xv0,|xf0]
    1920x1080 420v: configuration init returned nil
    1280x720, 1 interpolated frame: startSession -> OK in 10580.1 ms
    1280x720, 1 interpolated frame: 8 frames processed; first 39.5 ms, steady 19.65 ms/frame; process RSS 42 -> 70 MB
    configurationModelStatus=0 (DownloadRequired), configurationModelPercentageAvailable=0.00
```

Cost model:

- Session start is the expensive part and is not bounded: 0.25 s to 10.6 s on first use, much less on the second
  process launch (33 ms, 14 ms, 813 ms), which points to an on-disk compile cache [I].
- The four older processors work in 64-bit half-float RGBA. Feeding them decoder output means a conversion to
  `RGhA` and back per frame, on top of 10 to 20 ms of processing at 720p. They are editing tools, not playback tools.
- The two low-latency processors take and return `420v`, cost 2 to 3 ms per frame at these sizes, and cap the input
  at 1280x1280 (super resolution) and 1920x1080 (interpolation). A 1080p source cannot be super-resolved at all here.
- The super resolution scaler needs a model that is not part of the OS image, and, as section 0 records, touching the
  class was enough for the model to appear on this machine minutes later. [UNSUPPORTED, see Verification]

Verdict: none belongs in the portable API. If offered, it is a host-level post-process on frames ("enhance": upscale
or interpolate), off by default, enabled only by an explicit embedder flag, never reachable from guest input alone,
and started off the decode path because of the start cost. The guest-visible surface would be one capability bit and
one option on the frame-to-texture import, not seven objects.

### 1.4 The rest

- **Multi-pass encode** (`VTFrameSilo`, `VTMultiPassStorage`, `BeginPass` / `EndPass` / `GetTimeRangesForNextPass`).
  It works on the hardware H.264 encoder here [V-run]:
  ```
  without MultiPassStorage: BeginPass -> -12903, EndPass -> -12903, GetTimeRangesForNextPass -> -12903
  set MultiPassStorage on the hardware H.264 encoder -> 0
  pass 0: BeginPass 0, 20 frames, CompleteFrames 0, outputs 20 (47703 bytes), EndPass 0 in 0.8 ms, furtherPassesRequested=1, GetTimeRangesForNextPass 0: 1 range(s) first [0.000 s, +0.667 s]
  pass 1: BeginPass 0, 20 frames, CompleteFrames 0, outputs 20 (126045 bytes), EndPass 0 in 0.1 ms, furtherPassesRequested=0
  ```
  It requires resubmitting "identical source frames, frame properties and timestamps" per pass
  (`VTCompressionSession.h:438`) and replacing already-emitted samples, which WebCodecs' one-way `output` callback
  cannot express. Not v0. Note the misuse code: `kVTInvalidSessionErr`, not a parameter error.
- **`VTHDRPerFrameMetadataGenerationSession`**: Dolby Vision is the only format (`:54`). With no format requested the
  call returns 0 and attaches nothing [V-run]. Irrelevant.
- **`VTMotionEstimationSession`**: 1280x720 in, an 80x45 `2C0h` vector buffer out, 9.4 ms for the first call
  [V-run]. Irrelevant.
- **`VTRAWProcessingSession`, `VTCopyRAWProcessorExtensionProperties`, `VTCopyVideoDecoderExtensionProperties`**:
  macOS-only Media Extension plumbing for camera formats. Irrelevant.
- **`VTVideoEncoderList`**: 36 encoders listed here; only H.264, HEVC (and its alpha, depth and disparity wrappers),
  ProRes, JPEG and H.263 [REFUTED, see Verification] [V-run]. Per-encoder keys include `IsHardwareAccelerated`, `InstanceLimit`
  ("a global instance limit cap ... a scarce resource", `VTVideoEncoderList.h:48`), `PerformanceRating`,
  `QualityRating`, `SupportsFrameReordering`. No encoder on this machine reports `InstanceLimit`:
  ```
  avc1 com.apple.videotoolbox.videoencoder.ave.avc hw=1    instanceLimit=-    reorder=-    perf=400  quality=-    gpu=- selProps=0
  avc1 com.apple.videotoolbox.videoencoder.h264   hw=-    instanceLimit=-    reorder=-    perf=200  quality=-    gpu=- selProps=0
  avc1 com.apple.videotoolbox.videoencoder.h264.rtvc hw=-    instanceLimit=-    reorder=-    perf=-1   quality=-    gpu=- selProps=0
  hvc1 com.apple.videotoolbox.videoencoder.ave.hevc hw=1    instanceLimit=-    reorder=-    perf=400  quality=90   gpu=- selProps=1
  hvc1 com.apple.videotoolbox.videoencoder.hevc.vcp hw=-    instanceLimit=-    reorder=-    perf=0    quality=100  gpu=- selProps=1
  hvc1 com.apple.videotoolbox.videoencoder.hevc.rtvc hw=-    instanceLimit=-    reorder=-    perf=-1   quality=-    gpu=- selProps=0
  VTCopySupportedPropertyDictionaryForEncoder(3840x2160 hvc1) -> 0 encoder=com.apple.videotoolbox.videoencoder.ave.hevc keys=169 (no session created)
  ```
  `kVTVideoEncoderList_SupportsMultiPass` is declared `API_UNAVAILABLE` on every platform (`:51`).
- **`VTSession`**: section 2.3.

## 2. Every session function

### 2.1 VTDecompressionSession

Threading facts that apply to the whole table [V-run, `p2_decode_api` section B, 30 frames with B-frames]:

```
[A] H.264 stream: status 0, 30 samples. decode order as display-frame numbers (K = sync, d = droppable):
    0K 4 2 1d 3d 8 6 5d 7d 12 10 9d 11d 16 14 13d 15d 20 18 17d 19d 24 22 21d 23d 28 26 25d 27d 29K
  h264 hw flags=0                    outputs=30 errs=0 cb-before-DecodeFrame-returned=30/30 info.Async=0 cb-on-caller-thread=0/30
                                     output in PTS order=no, in decode order=YES; outputs before Finish=30, after Finish(returned 0)=30, after Wait(returned 0)=30; max NumberOfFramesBeingDecoded=0; 20.9 ms
  h264 hw Async                      outputs=30 errs=0 cb-before-DecodeFrame-returned=24/30 info.Async=0 cb-on-caller-thread=0/30
                                     output in PTS order=no, in decode order=YES; outputs before Finish=26, after Finish(returned 0)=26, after Wait(returned 0)=30; max NumberOfFramesBeingDecoded=4; 8.0 ms
  h264 hw Async|Temporal             outputs=30 errs=0 cb-before-DecodeFrame-returned=22/30 info.Async=0 cb-on-caller-thread=0/30
                                     output in PTS order=no, in decode order=YES; outputs before Finish=26, after Finish(returned 0)=27, after Wait(returned 0)=30; max NumberOfFramesBeingDecoded=4; 8.2 ms
                                     display-frame numbers in callback order: 0 4 2 1 3 8 6 5 7 12 10 9 11 16 14 13 15 20 18 17 19 24 22 21
  h264 sw Async                      outputs=30 errs=0 cb-before-DecodeFrame-returned=30/30 info.Async=0 cb-on-caller-thread=0/30
  hevc hw Async|Temporal             outputs=30 errs=0 cb-before-DecodeFrame-returned=26/30 info.Async=0 cb-on-caller-thread=0/30
                                     output in PTS order=no, in decode order=YES; outputs before Finish=27, after Finish(returned 0)=28, after Wait(returned 0)=30; max NumberOfFramesBeingDecoded=3; 6.7 ms
```

- The output callback **never** ran on the calling thread, including with flags 0, where the caller is blocked
  inside `DecodeFrame` while another thread runs the callback. A host lock held across `DecodeFrame` and taken in
  the callback deadlocks.
- Output order is decode order in all ten combinations tried (hardware H.264 and HEVC, software H.264; flags 0,
  Async, Async + Temporal, Temporal). `kVTDecodeFrame_EnableTemporalProcessing` did not reorder anything.
- The software H.264 decoder ignores the async flag (30 of 30 callbacks before return). Hardware async kept at most
  4 (H.264) or 3 (HEVC) frames in flight at 720p and was 2.6 times faster end to end than synchronous.
- `infoFlagsOut` never had `kVTDecodeInfo_Asynchronous` set, even when the decode was asynchronous.
- `FinishDelayedFrames` returned with frames still outstanding (26 or 27 of 30); `WaitForAsynchronousFrames`
  delivered all 30. This matches the header's "IMPORTANT NOTE" (`VTDecompressionSession.h:271-272`).

| Function (line) | Semantics from the header [V-hdr] | Observed [V-run] | wasmer-media call or event |
|---|---|---|---|
| `VTDecompressionSessionCreate` (124) | Inputs: format description, optional decoder specification ("NULL to let the video toolbox choose"), optional destination attributes ("NULL to set no requirements"), callback record; callback may be NULL "if and only if" the handler variants are used (`:110-118`) | `'avc1'` with **no `avcC`** creates with status 0. `'vp08'` -12906. `'mp4v'` + RequireHardware -12906. AV1 with a 4-byte `av1C` and no sequence header creates with status 0, hardware true. AV1 with `EnableHardware=false` -12906 | `configure`. Success is not validation; the first decode is |
| `VTDecompressionSessionInvalidate` (145) | "deterministic, orderly teardown"; otherwise teardown happens at last release, "hard to predict" (`:138-142`) | `DecodeFrame` afterwards returns -12903, no callback | `close`, and the first half of `reset` |
| `VTDecompressionSessionGetTypeID` (152) | CF type id | | none |
| `VTDecompressionSessionDecodeFrame` (185) | "If an error is returned from this function, there will be no callback" (`:158`). Sample buffer may hold several frames; then several callbacks with the same refcon (`:163, 175-176`). Flags clear means callback before return (`:170-171`) | Bad data never fails the call: the call returns 0 and the callback carries the error. A 3-sample buffer gave 3 callbacks with refcon 77 | `decode(chunk)`. The frame refcon carries the host's chunk id |
| `VTDecompressionOutputCallback` (86) | "will not necessarily be called in display order" (`:59`). Image is NULL on failure. "it is not safe to modify the returned imageBuffer" unless `kVTDecodeInfo_ImageBufferModifiable` (`:75-77`). PTS and duration come from `CMSampleBufferGetOutputPresentationTimeStamp` / `...OutputDuration` (`:79-83`) | See the attachment results below: trim and output-PTS overrides do reach the callback | source of the `output` event, after the host's reorder queue. Frames are read-only: a `VideoFrame` handle must never hand out a writable mapping of the decoder's buffer |
| `VTDecompressionSessionDecodeFrameWithOutputHandler` (256) | Per-call block instead of the session callback. "Cannot be called with a session created with a VTDecompressionOutputCallbackRecord" (`:229`). macOS 10.11 / iOS 9 | On a callback-style session: -12902. On a handler-style session plain `DecodeFrame`: -12902 | not needed: a Rust host passes a C callback and a refcon. Pick one style per session |
| `VTDecompressionSessionFinishDelayedFrames` (275) | Emit delayed frames; "may return before all delayed frames are emitted" (`:271`) | above | not used alone |
| `VTDecompressionSessionWaitForAsynchronousFrames` (299) | Waits for "any and all outstanding asynchronous and delayed frames"; calls Finish itself (`:293-296`) | above | `flush`: call it on a host worker thread, then drain the reorder queue, then resolve |
| `VTDecompressionSessionCanAcceptFormatDescription` (287) | "test whether a format change is sufficiently minor" (`:282-284`) | same description 1; equal description from another encoder instance 1; 640x360 H.264 0; HEVC 0. Ignoring the answer: `DecodeFrame` returns **-12916 synchronously, no callback** | internal, on every `configure` after the first and on in-band parameter-set changes: false means flush, new session |
| `VTDecompressionSessionCopyBlackPixelBuffer` (316) | "The pixel buffer is in the same format that the session is decompressing to" (`:308`) | Works before any decode: `1280x720 '420v' IOSurface=yes` | none. Possible internal use: a placeholder frame after session loss |
| `VTIsHardwareDecodeSupported` (331) | Per codec type only. "does not guarantee that hardware decode resources will be available at all times" (`:327-328`). 10.13 / 11.0 | `avc1=1 hvc1=1 muxa=1 dvh1=1 vp09=1 av01=1 mp4v=0 jpeg=1 apcn=1` (after the VP9 registration) | one input to `isConfigSupported` |
| `VTIsStereoMVHEVCDecodeSupported` (344) | 14.0 / 17.0 | 1 | none in v0 |
| `VTDecompressionSessionSetMultiImageCallback` (397) | Installs a second callback that receives a `CMTaggedBufferGroup` per frame; it "will also be used when DecodeFrame operations fail"; the single-image callback is then used only for single-image output (`:391-394`). 14.0 / 17.0, no tvOS, unavailable in Swift | not run | none in v0. Later: one decoded sample yielding N images with one PTS means the frame handle would need a layer index |
| `VTDecompressionSessionDecodeFrameWithMultiImageCapableOutputHandler` (475) | Block variant: receives either an image buffer or a tagged buffer group (`:418-429`) | not run | none in v0 |
| `VTDecompressionSessionDecodeFrameWithOptions` (517), `...WithOptionsAndOutputHandler` (561) | Adds a per-frame options dictionary; "Only keys with `kVTDecodeFrameOptionKey_` prefix" (`:503-504`). 15.0 / 18.0. The only two keys are for a `SCVideoStreamAnalyzer` (`VTDecompressionProperties.h:517-537`) | `frameOptions=NULL` returns 0 | none |

Output buffer with no destination attributes [V-run]:

```
  output with NULL destination attributes: '420v' 1280x720 planes=2 IOSurface=yes cleanRect=1280x720@0,0 displaySize=1280x720 bytesPerRow[0]=1280
  propagated attachments: { CGColorSpace = "<CGColorSpace ...> (kCGColorSpaceICCBased; kCGColorSpaceModelRGB; HDTV)"; CVFieldCount = 1; CVImageBufferChromaLocationBottomField = Left; CVImageBufferChromaLocationTopField = Left; CVImageBufferColorPrimaries = "ITU_R_709_2"; CVImageBufferTransferFunction = "ITU_R_709_2"; CVImageBufferYCbCrMatrix = "ITU_R_709_2"; ColorInfoGuessedBy = VideoToolbox; }
  destination 'BGRA': create 0, output 'BGRA' status=0, PixelBufferPoolIsShared=false, first decode 17.9 ms
  destination 'y420': create 0, output 'y420' status=0, PixelBufferPoolIsShared=false, first decode 2.4 ms
  destination 'x420': create 0, output 'x420' status=0, PixelBufferPoolIsShared=false, first decode 5.1 ms
  destination '420f': create 0, output '420f' status=0, PixelBufferPoolIsShared=false, first decode 6.2 ms
```

- The test stream carried no colour description. VideoToolbox filled in BT.709 and marked it with
  `ColorInfoGuessedBy = VideoToolbox`. That key has no constant in the CoreVideo, CoreMedia or VideoToolbox headers
  [V-hdr, `grep`]. A host that wants to apply the page's `colorSpace` over a guess can detect the guess this way,
  at the cost of depending on an undocumented key.
- Any requested output format is honoured, and each one flips `PixelBufferPoolIsShared` to false. [REFUTED, see Verification]

Sample attachments and flags, each on a key frame in a fresh session [V-run]:

```
  no attachments                                 cb: status=0 infoFlags=0x0 image=yes 420v pts=0/30000 dur=1001/30000
  kCMSampleAttachmentKey_DoNotDisplay=true       cb: status=0 infoFlags=0x0 image=yes 420v pts=0/30000 dur=1001/30000
  kCMSampleAttachmentKey_DisplayImmediately=true cb: status=0 infoFlags=0x0 image=yes 420v pts=0/30000 dur=1001/30000
  TrimDurationAtStart=500/30000                  cb: status=0 infoFlags=0x0 image=yes 420v pts=500/30000 dur=501/30000
  SetOutputPresentationTimeStamp(9000/30000)     cb: status=0 infoFlags=0x0 image=yes 420v pts=9000/30000 dur=1001/30000
  flag kVTDecodeFrame_DoNotOutputFrame           cb: status=0 infoFlags=0x0 image=NULL pts=0/30000 dur=1001/30000
  with OnlyTheseFrames=KeyFrames: 30 samples in, callbacks=30, with image=2, FrameDropped flag=28, error status=0
```

- `DoNotDisplay` and `DisplayImmediately` do nothing in a decompression session; they are instructions to a
  renderer. "Decode but do not output" is the **flag** `kVTDecodeFrame_DoNotOutputFrame`: status 0, NULL image, and
  no `FrameDropped` bit.
- `TrimDurationAtStart` and an explicit output PTS change the timestamp and duration the callback reports. The host
  must not set either on video samples, or its chunk-to-frame timestamp identity breaks.
- A NULL image has three distinct meanings: error (status non-zero), suppressed (`DoNotOutputFrame`), dropped
  (`kVTDecodeInfo_FrameDropped`). There is always exactly one callback per submitted frame in these runs.

### 2.2 VTCompressionSession

Output timing [V-run, `p5_encode_api` section B, 24 frames 15 ms apart]:

```
  h264 hw, defaults                  encoder=com.apple.videotoolbox.videoencoder.ave.avc
                                     first output after 1 frames in; outputs during an EncodeFrame call=1/24; max NumberOfPendingFrames=3; outputs before CompleteFrames=23;
                                     emit order (display frame numbers, K = sync): 0K 4 2 1 3 6 5 8 7 10 9 12 11 14 13 16 15 18 17 20 19 22 21 23
  h264 hw, reordering off + RealTime first output after 1 frames in; ... max NumberOfPendingFrames=0; outputs before CompleteFrames=24; ... callback on caller thread=0/24; output reordered=no
    (set MaxFrameDelayCount -> -12900)
  h264 low-latency rate control      encoder=com.apple.videotoolbox.videoencoder.h264.rtvc
                                     first output after 1 frames in; outputs during an EncodeFrame call=24/24; max NumberOfPendingFrames=0; outputs before CompleteFrames=24;
                                     callbacks with kVTEncodeInfo_FrameDropped=1, callbacks with a NULL sample buffer=1 (refcons: 1[status 0 flags 0x2])
  h264 sw, defaults                  encoder=com.apple.videotoolbox.videoencoder.h264
                                     first output after 15 frames in; outputs during an EncodeFrame call=10/24; max NumberOfPendingFrames=14; outputs before CompleteFrames=10;
                                     CompleteFrames(until frame 12) -> 0: outputs=24 (highest display frame emitted=23); CompleteFrames(invalid) -> 0: outputs=24; ...
```

| Function (line) | Semantics from the header [V-hdr] | Observed [V-run] | wasmer-media call or event |
|---|---|---|---|
| `VTCompressionSessionCreate` (142) | Width, height, codec type, optional encoder specification, optional source buffer attributes, optional compressed-data allocator ("may trigger an extra buffer copy", `:130`), callback. "If the video encoder cannot support the provided width and height it may change them" (`:115`). Callback "may be called asynchronously, on a different thread" (`:133`) | `'av01'` -12908, `'vp09'` -12908. 1281x721 creates, and the output description says **1280x720**. 16x16 to 16384x8640 all create for H.264 and HEVC | `configure`. Read the coded size back from the first output's format description |
| `VTCompressionSessionInvalidate` (167) | Deterministic teardown (`:160-164`) | `EncodeFrame` afterwards: -12903 | `close`, first half of `reset` |
| `VTCompressionSessionGetTypeID` (174) | CF type id | | none |
| `VTCompressionSessionGetPixelBufferPool` (195) | Pool of "ideal source pixel buffers"; if client and encoder attributes cannot be reconciled the pool follows the client's and "the Video Toolbox converts each CVImageBuffer internally"; cheap enough to call per frame; may change when properties change (`:180-192`) | Non-NULL even with NULL source attributes. `{420v}` attributes: shared pool, IOSurface buffers. `{BGRA}` attributes: `PixelBufferPoolIsShared=false` | internal: where the host allocates the IOSurface it converts guest pixels into (via 1.1) |
| `VTCompressionSessionPrepareToEncodeFrames` (212) | Optional early resource allocation; "Extra calls ... will have no effect" (`:204-207`) | 1.6 ms; second call 0. Returns 0 even for 16384x8640 | call inside `configure` so allocation failures surface there; it does **not** validate the size |
| `VTCompressionSessionEncodeFrame` (247) | "The client should not modify the pixel data after making this call. The session and/or encoder will retain the image buffer as long as necessary" (`:220-221`). "Each presentation timestamp passed to a session must be greater than the previous one" (`:229`). Per-frame properties dictionary; duration may be invalid | An equal PTS and a backwards PTS both returned 0 and encoded with status 0 (hardware H.264, no reordering). A 640x360 frame into a 1280x720 session is silently scaled. A BGRA frame is accepted. A `malloc`-backed `y420` buffer is accepted and its retain count is 2 after the call returns, with no output yet | `encode(frame, {keyFrame})`. The host must enforce increasing timestamps itself and must own the pixels until the output callback |
| `VTCompressionOutputCallback` (81) | "called in decode order (which is not necessarily the same as display order)" (`:63-64`). Sample buffer NULL on failure or drop (`:77-78`) | Never on the caller thread. Low-latency H.264 dropped frame 1: status 0, flags `0x2`, NULL sample | `output` event with `EncodedVideoChunk`; a drop is not an error and produces no chunk |
| `VTCompressionSessionEncodeFrameWithOutputHandler` (314) | Block per frame; "Cannot be called with a session created with a VTCompressionOutputCallback" (`:287`). 10.11 / 9.0 | -12902 on a callback-style session | not needed |
| `VTCompressionSessionCompleteFrames` (334) | Numeric time: frames "up to and including this timestamp will be emitted before the function returns". Non-numeric: "all pending frames" (`:328-331`) | Software H.264 with 14 frames pending and a time of frame 12: **all 24** were emitted, not only 0..12 | `flush` = `CompleteFrames(kCMTimeInvalid)` on a worker thread. Do not build partial flush on the timestamp form |
| `VTIsStereoMVHEVCEncodeSupported` (346) | 14.0 / 17.0 | 1 | none in v0 |
| `VTCompressionSessionEncodeMultiImageFrame` (380), `...WithOutputHandler` (425) | Takes a `CMTaggedBufferGroup` instead of one image buffer; needs `kVTCompressionPropertyKey_MVHEVCVideoLayerIDs`. 14.0 / 17.0, no tvOS; the first is unavailable in Swift | not run | none in v0 (stereo) |
| `VTCompressionSessionBeginPass` (456) | Must precede `EncodeFrame` in multi-pass; "an error" without `MultiPassStorage`; `kVTCompressionSessionBeginFinalPass` flag (`:450-453`) | -12903 without storage; 0 with it | none in v0 |
| `VTCompressionSessionEndPass` (473) | "can take a long time"; reports whether another pass is wanted; NULL out-pointer means "certain to use this as the final pass" (`:465-470`) | 0.8 ms; further pass requested after pass 0 | none in v0 |
| `VTCompressionSessionGetTimeRangesForNextPass` (493) | C array owned by the session, valid until the next `EndPass`; ranges include start, exclude end (`:482-490`) | one range [0, 0.667 s) | none in v0 |

Shape of an output sample [V-run, `p5_encode_api` section C]:

```
  H.264: first output sample
    data: 1302 bytes, contiguous=1, first 8 bytes 00 00 00 35 06 05 2d 47 -> big-endian length 53 then NAL header byte 0x06 (Annex B start code present: no)
    NAL units: type6(53) type5(1241)
    format description: parameter sets=2 (status 0), NALUnitHeaderLength=4, dimensions=1280x720
    extension atom 'avcC': 30 bytes, starts 01 64 00 1f ff
    sample attachments[0]: {     DependsOnOthers = 0; }
    timing: pts=0 dts=0 (timescale 30000) duration=1001
  HEVC: first output sample
    NAL units: type39(59) type20(3266)
    format description: parameter sets=3 (status 0), NALUnitHeaderLength=4, dimensions=1280x720
    extension atom 'hvcC': 99 bytes, starts 01 01 60 00 00
    sample attachments[0]: {     DependsOnOthers = 0;     HEVCSyncSampleNALUnitType = 20; }
```

- Output is 4-byte length-prefixed NAL units. Parameter sets are **not** in the sample; they are in the format
  description, and the complete `avcC` / `hvcC` record is available as a ready-made byte string in
  `kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms`. That byte string is exactly WebCodecs
  `decoderConfig.description`. No record needs to be assembled by hand.
- A key frame is a sample without `kCMSampleAttachmentKey_NotSync` ("absence of this key implies Sync",
  `CM:CMSampleBuffer.h:1504`).
- `ForceKeyFrame` in the per-frame dictionary works: `10:- 11:- 12:K 13:-`.
- `AverageBitRate`, `ProfileLevel` and `AllowFrameReordering` can all be set after frames have been encoded
  (status 0); whether the last two take effect mid-stream was not examined.

Things that fail late, not at `configure` [V-run]:

```
  one frame H.264 8192x4320: EncodeFrame -> 0, CompleteFrames -> 0, callback status 0, output 8192x4320 6897 bytes, 369 ms, hardware=?
  one frame HEVC 8192x4320: EncodeFrame -> 0, CompleteFrames -> 0, callback status 0, output 8192x4320 8803 bytes, 86 ms, hardware=true
  one frame H.264 16384x8640: EncodeFrame -> 0, CompleteFrames -> 0, callback status -10279, output 0x0 0 bytes, 1 ms, hardware=?
  one frame HEVC 16384x8640: EncodeFrame -> 0, CompleteFrames -> 0, callback status -12902, output 0x0 0 bytes, 1 ms, hardware=?
  variant 1 (HEVC Main10, HLG/2020 session properties, untagged source frames): complete 0 firstErr -12902 n 0
  variant 2 (same, source frames tagged 2020/HLG): complete 0 firstErr 0 n 4
```

- 8192x4320 H.264 silently lands on an encoder for which `UsingHardwareAcceleratedVideoEncoder` is unsupported
  (printed `?`) and takes 369 ms per frame [UNSUPPORTED, see Verification]; HEVC at the same size is hardware.
- 16384x8640 creates, prepares, accepts the frame, and reports the failure only in the output callback, with a code
  that is not in `VTErrors.h` for H.264 (-10279).
- An HDR session whose source buffers lack matching colour attachments fails every frame in the callback with
  -12902. Tagging the buffers, or `HDRMetadataInsertionMode = None`, fixes it. (The last two lines are condensed from
  `p1c_hdr_encode_tags.log`, whose own lines read `variant 1 create 0` ... `complete 0 firstErr -12902 n 0`.)

### 2.3 VTSession

| Function (line) | Header [V-hdr] | Observed [V-run] |
|---|---|---|
| `VTSessionCopySupportedPropertyDictionary` (52) | Keys are the supported property keys; values are dictionaries with optional type, read/write status, serialisable flag, value range or list, documentation (`:39-46`) | Decoders: 33 to 45 keys, and almost every value dictionary is empty (no type, no read/write status); `EnableSliceQpExtraction` maps to a bare string, not a dictionary. Encoders: 71 to 169 keys with type and status on most. 12 to 74 of the keys have no public constant. Crashes on a rotation session (1.2) |
| `VTSessionSetProperty` (82) | "Setting a property value to NULL restores the default value" (`:79`) | Unknown key -12900; read-only key -12901; wrong value type -12780 (not a `VTErrors.h` code) |
| `VTSessionCopyProperty` (112) | Returns a retained CF object; `kVTPropertyNotSupportedErr` for unsupported keys (`:109`) | A key can be listed as supported and still return -12900 on read (`MaximizePowerEfficiency`, `GeneratePerFrameHDRDisplayMetadata` on H.264) |
| `VTSessionSetProperties` (126) | Sets several at once | not run |
| `VTSessionCopySerializableProperties` (140) | "those which can be saved and applied to a different session" (`:136`) | Empty for every decode and encode session tried |

Design reading: the supported-property dictionary is a usable **key presence** test for encoders and decoders and
nothing more. The host should hold a fixed allow-list of keys it sets, test presence once per session, and treat
-12900 on any optional property as "skip", never as a configure failure.

## 3. Property and specification keys

How to read the "Listed here" column: one letter per session created by `p1_props`, `Y` when the key appears in that
session's `VTSessionCopySupportedPropertyDictionary`, `-` when it does not [V-run]. Type, availability and R/W are
from the header line cited [V-hdr]. "WebCodecs field" is [I].

### 3.1 VTDecompressionProperties.h (complete: 30 property keys)

| Key (`kVTDecompressionPropertyKey_` + ...) | Line | Type | Since macOS / iOS | R/W | Listed here: h264-hw, h264-sw, hevc-hw, hevc-sw, hevc10-HLG, vp9, av1 | What it does | WebCodecs field | Design |
|---|---|---|---|---|---|---|---|---|
| `PixelBufferPool` | 56 | CVPixelBufferPool | 10.8 / 8.0 | R | `YYYYYYY` | The pool output buffers come from; always compatible with the attributes given at create. | none | internal (diagnostics only) |
| `PixelBufferPoolIsShared` | 67 | CFBoolean | 10.8 / 8.0 | R | `YYYYYYY` | False when decoder and client attributes could not be reconciled, so a second pool and a conversion copy sit after the decoder. | none | internal: assert true on the zero-copy path; false means a hidden VTPixelTransfer (probe D) |
| `OutputPoolRequestedMinimumBufferCount` | 91 | CFNumber | 10.9 / 8.0 | RW | `YYYYYYY` | Minimum buffers kept in the output pool; setting it mid-session creates a new pool. Header: not needed for general playback. | none | ignore (maybe internal for a fixed-depth frame queue) |
| `NumberOfFramesBeingDecoded` | 105 | CFNumber | 10.8 / 8.0 | R | `YYYYYYY` | Frames currently inside the decoder; may fall asynchronously. | decodeQueueSize (only the in-decoder part) | internal: diagnostics; the host counter is authoritative |
| `MinOutputPresentationTimeStampOfFramesBeingDecoded` | 114 | CMTime dict | 10.8 / 8.0 | R | `YYYYYYY` | Smallest output PTS in flight. | none | ignore |
| `MaxOutputPresentationTimeStampOfFramesBeingDecoded` | 123 | CMTime dict | 10.8 / 8.0 | R | `YYYYYYY` | Largest output PTS in flight. | none | ignore |
| `ContentHasInterframeDependencies` | 137 | CFBoolean | 10.8 / 8.0 | R, optional | `-------` | Whether the content has inter-frame dependencies, if the decoder knows. | none | ignore (no session here reports it) |
| `UsingHardwareAcceleratedVideoDecoder` | 183 | CFBoolean | 10.9 / 17.0 | R | `Y-Y-YYY` | True when a hardware decoder was selected. | hardwareAcceleration (result side) | use internally and report in the configure result; on software sessions the read fails with -12900 instead of returning false |
| `RealTime` | 197 | CFBoolean or NULL | 10.10 / 8.0 | RW, default true | `YYYYYYY` | Hint: false lets the pipeline run at lower priority. | none | internal: false for non-playback uses (thumbnails, transcode); candidate host hint |
| `MaximizePowerEfficiency` | 211 | CFBoolean or NULL | 10.14 / 8.0 | RW, default false | `YYYYYYY` | Background/low-power hint. Undefined behaviour if combined with RealTime. | none | internal, later (background tabs); never together with RealTime=true |
| `ThreadCount` | 220 | CFNumber | 10.8 / 8.0 | RW, optional | `-Y-Y---` | Threads used by the codec, or a suggestion. | none | internal: cap software decoders; hardware sessions reject it (-12900) |
| `FieldMode` | 234 | CFString enum | 10.8 / 8.0 | RW, optional | `-Y-----` | Interlace handling: BothFields, TopFieldOnly, BottomFieldOnly, SingleField, DeinterlaceFields. | none | ignore in v0 (WebCodecs has no interlace model); only the software H.264 decoder lists it here |
| `DeinterlaceMode` | 251 | CFString enum | 10.8 / 8.0 | RW, optional | `-------` | VerticalFilter (default) or Temporal; Temporal needs kVTDecodeFrame_EnableTemporalProcessing. | none | ignore |
| `ReducedResolutionDecode` | 264 | CFDictionary{Width,Height} | 10.8 / 8.0 | RW, optional | `-------` | Decode at a smaller size. | none | ignore (no session here supports it) |
| `ReducedCoefficientDecode` | 277 | CFNumber | 10.8 / 8.0 | RW, optional | `-------` | Decoder-specific approximation. | none | ignore |
| `ReducedFrameDelivery` | 294 | CFNumber 0.0..1.0 | 10.8 / 8.0 | RW, optional | `YYYYYYY` | Fraction of frames to deliver; the rest may be dropped. | none | ignore (the host decides what to drop) |
| `OnlyTheseFrames` | 306 | CFString enum | 10.8 / 8.0 | RW, optional | `YYYYYYY` | AllFrames, NonDroppableFrames, IFrames, KeyFrames. | none | internal, later: key-frame-only scrubbing. Dropped frames still produce a callback (status 0, FrameDropped, NULL image; probe G) |
| (`kVTDecompressionProperty_`)`TemporalLevelLimit` | 324 | CFNumber | 10.13 / 11.0 | RW, optional | `YYYYYYY` | Decode only temporal levels up to N (HEVC hierarchical streams). | none (SVC decode) | useful later |
| `SuggestedQualityOfServiceTiers` | 339 | CFArray | 10.8 / 8.0 | R, optional | `YYYYYYY` | Ordered list of property sets, full quality first, for falling back when decode cannot keep up. | none | internal, later |
| `SupportedPixelFormatsOrderedByQuality` | 350 | CFArray of pixel formats | 10.8 / 8.0 | R, optional | `------Y` | Decoder output formats, best first. | none | internal: pick the output format; only the AV1 session lists it here |
| `SupportedPixelFormatsOrderedByPerformance` | 361 | CFArray of pixel formats | 10.8 / 8.0 | R, optional | `-------` | Decoder output formats, fastest first. | none | ignore (not supported here) |
| `PixelFormatsWithReducedResolutionSupport` | 371 | CFArray of pixel formats | 10.8 / 8.0 | R, optional | `-------` | Formats usable with ReducedResolutionDecode. | none | ignore |
| `AllowBitstreamToChangeFrameDimensions` | 396 | CFBoolean | 15.0 / 18.0 | RW, optional | `------Y` | AV1-style per-frame size changes: true = each output buffer has the bitstream size, false = padded to the description size. Defaults to true for apps linked against a recent SDK. | none (affects per-frame codedWidth/codedHeight) | internal: leave true; read the size from every buffer, never from the config |
| `PixelTransferProperties` | 411 | CFDictionary | 10.8 / 8.0 | RW | `YYYYYYY` | Configures the VTPixelTransferSession the decompression session inserts when the requested output differs from the decoder output. | none | internal, only if the host ever requests a converted output |
| `UsingGPURegistryID` | 449 | CFNumber | 10.15 / 13.0 | R | `YYYYYYY` | Registry ID of the eGPU decoding; NULL for built-in or software. (String value on this OS is "UsingMetalRegistryID".) | none | ignore |
| `PropagatePerFrameHDRDisplayMetadata` | 457 | CFBoolean | 11.0 / 14.0 | RW, default true | `----Y--` | Copy per-frame HDR display metadata from the bitstream to the output buffer. | none | leave default; listed only by the HEVC Main10 HLG session here |
| `GeneratePerFrameHDRDisplayMetadata` | 467 | CFBoolean | 14.0 / 17.0 | RW, default false | `YYYYYYY` | Analyse each decoded HLG frame and attach generated metadata. | none | ignore (extra work per frame) |
| `DecoderProducesRAWOutput` | 480 | CFBoolean | 15.0 / - | R, optional, macOS only | `-------` | Decoder emits camera RAW needing a VTRAWProcessingSession. | none | ignore |
| `RequestRAWOutput` | 495 | CFBoolean | 15.0 / - | RW, optional, macOS only | `YYYYYYY` | Return unprocessed RAW; destination attributes are then ignored. | none | ignore |
| `RequestedMVHEVCVideoLayerIDs` | 513 | CFArray of CFNumber | 14.0 / 17.0 | RW, optional | `--Y-Y--` | MV-HEVC layers to decode; needs the multi-image callback. NULL = base layer only. | none | ignore in v0 (stereo later) |

Specification keys (passed to `VTDecompressionSessionCreate`, not session properties):

| Key | Line | Type | Since macOS / iOS | What it does [V-hdr] | WebCodecs field | Design |
|---|---|---|---|---|---|---|
| `kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder` | 152 | CFBoolean, default true | 10.9 / 17.0 | False forbids hardware. "In MacOS 10.15 and later, hardware decode is enabled ... by default" (`:150`) | `hardwareAcceleration: "prefer-software"` -> false | expose through `hardwareAcceleration`. [V-run] H.264 and HEVC have software decoders; AV1 with this set to false fails with -12906 |
| `kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder` | 172 | CFBoolean | 10.9 / 17.0 | Create fails if hardware is not possible; reasons listed include "the hardware decode resources on the machine are busy" (`:167-170`) | `hardwareAcceleration: "prefer-hardware"` | internal: use when a bundled software decoder exists for the codec, so a failure falls back to it |
| `kVTVideoDecoderSpecification_RequiredDecoderGPURegistryID` | 423 | CFNumber | 10.13 / 11.3 | Removable GPU only (`:420`) | none | ignore |
| `kVTVideoDecoderSpecification_PreferredDecoderGPURegistryID` | 439 | CFNumber | 10.13 / 11.3 | Removable GPU only | none | ignore |

Per-frame option keys (for `...DecodeFrameWithOptions`): `kVTDecodeFrameOptionKey_ContentAnalyzerRotation` (525),
`kVTDecodeFrameOptionKey_ContentAnalyzerCropRectangle` (537), both macOS 26 / iOS 26, both "not used unless you have
attached a `SCVideoStreamAnalyzer`" [V-hdr]. Ignore.

Enumerated values: `kVTDecompressionProperty_FieldMode_{BothFields, TopFieldOnly, BottomFieldOnly, SingleField, DeinterlaceFields}` (235-239),
`kVTDecompressionProperty_DeinterlaceMode_{VerticalFilter, Temporal}` (252-253),
`kVTDecompressionProperty_OnlyTheseFrames_{AllFrames, NonDroppableFrames, IFrames, KeyFrames}` (307-310),
`kVTDecompressionResolutionKey_{Width, Height}` (265-266) [V-hdr].

What the decoders actually reported [V-run]:

- `SuggestedQualityOfServiceTiers`, hardware H.264: `OnlyTheseFrames = AllFrames`, `NonDroppableFrames`, `IFrames`,
  `KeyFrames`. The HEVC decoders add `TemporalLevelLimit` as the second tier. The HEVC decoders (hardware and
  software) and the software H.264 decoder add a last tier of `KeyFrames` with `ReducedFrameDelivery = 0.5`.
- `ThreadCount` reads 3 on the software H.264 decoder; setting it on a hardware decoder returns -12900.
- `ReducedResolutionDecode`, `ContentHasInterframeDependencies`, `DeinterlaceMode`,
  `SupportedPixelFormatsOrderedByPerformance` are supported by no session tried.
- `AllowBitstreamToChangeFrameDimensions` exists only on the AV1 session and reads `true`.
- `PropagatePerFrameHDRDisplayMetadata` appears only on the HEVC Main10 HLG session (reads `true`).
- Keys with no public constant on the H.264 hardware session (18): `ActiveVideoResolution ClientPID DecoderUsage
  EnableIOFenceDecode EnableSliceQpExtraction ForgetCachedIOSurfaces MaxAgeForOutputPixelBufferPool
  MaxDecoderPixelRate MaxFrameIDOfFramesInDecoder MinFrameIDOfFramesInDecoder NegotiationDetails
  NumberOfFramesInDecoder PoolPixelBufferAttributes PoolPixelBufferAttributesSeed PowerLogSessionID
  ThrottleForBackground UsingSandboxedVideoDecoder VideoResolutionAdaptationType`. The AV1 session adds
  `AV1FilmGrainMode` and `RequestedMVAV1SpatialIDs`. Not for use; recorded because `UsingSandboxedVideoDecoder`
  bears on `apple.md` open question 11.

### 3.2 VTCompressionProperties.h (complete: 84 property keys)

| Key (`kVTCompressionPropertyKey_` + ...) | Line | Type | Since macOS / iOS | R/W (header) | Listed here: h264-hw, h264-sw, h264-LL, hevc-hw, hevc-sw, hevc-LL | What it does | WebCodecs field | Design |
|---|---|---|---|---|---|---|---|---|
| `NumberOfPendingFrames` | 92 | CFNumber | 10.8 / 8.0 | R | `YYYYYY` | Frames submitted and not yet emitted; may fall asynchronously. | encodeQueueSize (in-encoder part) | internal: diagnostics |
| `PixelBufferPoolIsShared` | 103 | CFBoolean | 10.8 / 8.0 | R | `YYYYYY` | False when client and encoder buffer attributes differ, so the session converts every frame. | none | internal: assert true (false for BGRA source attributes, probe A) |
| `VideoEncoderPixelBufferAttributes` | 112 | CFDictionary | 10.8 / 8.0 | R | `YYYYYY` | The encoder's native input attributes (35 pixel formats for hardware H.264 here). | none | internal: choose the input format so no conversion is inserted |
| `MaxKeyFrameInterval` | 144 | CFNumber int | 10.8 / 8.0 | RW | `YYYYYY` | Max frames between key frames; 0 = encoder decides; 1 = all key frames. | none (WebCodecs has only per-frame keyFrame) | internal default (large), plus a host extension field |
| `MaxKeyFrameIntervalDuration` | 161 | CFNumber seconds | 10.8 / 8.0 | RW | `YYYYYY` | Max seconds between key frames; 0 = no limit; enforced together with the frame count. | none | internal default |
| `AllowTemporalCompression` | 171 | CFBoolean | 10.8 / 8.0 | RW, default true | `YYYYYY` | False forces key-frame-only output. | none | ignore (use MaxKeyFrameInterval=1 if ever needed) |
| `AllowFrameReordering` | 184 | CFBoolean | 10.8 / 8.0 | RW, default true | `YYYYYY` | Permits B-frames, so output is in decode order with PTS != DTS. | latencyMode ("realtime" -> false) | set from latencyMode; note the default is true |
| `AllowOpenGOP` | 198 | CFBoolean | 10.14 / 12.0 | RW | `Y--Y--` | HEVC: allow dependencies across sync samples (default true). | none | internal: set false, a WebCodecs key chunk must be a random-access point |
| `AverageBitRate` | 214 | CFNumber bits/s | 10.8 / 8.0 | RW | `YYYYYY` | Long-term soft target; 0 = encoder decides. | bitrate | expose; can be changed between frames (probe D) |
| `DataRateLimits` | 249 | CFArray [bytes, seconds, ...] | 10.8 / 8.0 | RW | `YYYY-Y` | Up to two hard caps over a window. | bitrateMode "variable" (cap) | internal: derive from bitrate |
| `Quality` | 265 | CFNumber 0.0..1.0 | 10.8 / 8.0 | RW | `Y--YY-` | Quality target; 1.0 = lossless where supported; for some formats a fixed QP. | none (closest: bitrateMode "quantizer") | ignore in v0 |
| `TargetQualityForAlpha` | 279 | CFNumber 0.0..1.0 | 10.15 / 13.0 | RW | `------` | Alpha-plane quality; HEVC-with-alpha only. | alpha "keep" (tuning) | later, with alpha |
| `MoreFramesBeforeStart` | 296 | CFBoolean | 10.8 / 8.0 | RW | `YY-Y--` | This session continues a previous segment. | none | ignore (segmented/parallel export) |
| `MoreFramesAfterEnd` | 309 | CFBoolean | 10.8 / 8.0 | RW | `YY-Y--` | Another segment follows this session. | none | ignore |
| `PrioritizeEncodingSpeedOverQuality` | 328 | CFBoolean or NULL | 11.0 / 14.0 | RW | `Y--Y--` | Speed over quality. Hardware H.264/HEVC default to quality. | latencyMode "realtime" (hint) | set true for realtime (header recommendation, lines 61-65) [UNSUPPORTED, see Verification] |
| `ConstantBitRate` | 349 | CFNumber bits/s | 13.0 / 16.0 | RW | `Y--Y--` | CBR with padding; not compatible with AverageBitRate, DataRateLimits, VariableBitRate. | bitrateMode "constant" | expose via bitrateMode; fall back when -12900 |
| `EstimatedAverageBytesPerFrame` | 360 | CFNumber | 13.0 / 16.0 | R | `------` | Estimated bytes per frame for the current settings (ProRes-style encoders). String value is "kVTProCodecPropertyKey_AverageBytesPerFrame". | none | ignore |
| `VariableBitRate` | 375 | CFNumber bits/s | 26.0 / 26.0 | RW | `Y--Y--` | VBR target; not compatible with AverageBitRate, ConstantBitRate, DataRateLimits, low-latency rate control. | bitrateMode "variable" | expose via bitrateMode on OS 26+, else AverageBitRate + DataRateLimits |
| `VBVMaxBitRate` | 389 | CFNumber bits/s | 26.0 / 26.0 | RW | `Y--Y--` | Peak rate entering the VBV model in VBR mode. | none | internal with VariableBitRate |
| `VBVBufferDuration` | 406 | CFNumber seconds | 26.0 / 26.0 | RW | `Y--Y--` | VBV size; header default 2.5 s (this session reads back 1.0). | none | internal |
| `VBVInitialDelayPercentage` | 421 | CFNumber 0..100 | 26.0 / 26.0 | RW | `Y--Y--` | Initial VBV delay; default 90. | none | ignore |
| `ProfileLevel` | 434 | CFString enum | 10.8 / 8.0 | RW | `YYYYYY` | Profile and level of the output stream. | codec (avc1.PPCCLL, hvc1...) | set from the codec string; read the supported list per session |
| `OutputBitDepth` | 501 | CFNumber | 12.3 / 15.4 | RW | `---Y--` | Force 8 or 10 bit output when the profile allows both. | codec (profile) | internal for HEVC Main10 |
| `HDRMetadataInsertionMode` | 520 | CFString enum | 11.0 / 14.0 | RW, default Auto | `YYYYYY` | None, Auto, RequestSDRRangePreservation (26.0). | colorSpace (HDR) | internal: needs consistent colour tags on source buffers, or None (probe p1c) |
| `H264EntropyMode` | 538 | CFString enum | 10.9 / 8.0 | RW | `YYY--Y` | CAVLC or CABAC. | none | ignore (profile decides) |
| `Depth` | 551 | CFNumber | 10.8 / 8.0 | RW | `--Y--Y` | Pixel depth for formats tied to RGB depths. | none | ignore |
| `PreserveAlphaChannel` | 562 | CFBoolean | 13.0 / 16.0 | RW | `------` | Encode or discard source alpha. | alpha "keep"/"discard" | later, with alpha |
| `MaxFrameDelayCount` | 580 | CFNumber | 10.8 / 8.0 | RW in header | `Y--Y--` | Max frames the encoder may hold; default unlimited (-1). | latencyMode | cannot be relied on: hardware H.264/HEVC list it read-only (value 3) and reject a set with -12900 (probe B) |
| `MaxH264SliceBytes` | 592 | CFNumber | 10.8 / 8.0 | RW | `------` | Max slice size. | none | ignore (no session here supports it) |
| `RealTime` | 613 | CFBoolean or NULL | 10.9 / 8.0 | RW, default NULL | `YYYYYY` | True: frames arrive at wall-clock rate. False: offline. | latencyMode | set from latencyMode |
| `MaximizePowerEfficiency` | 628 | CFBoolean or NULL | 10.14 / 12.0 | RW | `YYYYYY` | Background/low-power hint; ignored when RealTime is true. | none | internal, later |
| `SourceFrameCount` | 645 | CFNumber | 10.8 / 8.0 | RW | `YYYYYY` | Exact number of frames to come, if known. | none | ignore |
| `ExpectedFrameRate` | 659 | CFNumber fps | 10.8 / 8.0 | RW | `YYYYYY` | Expected cadence; used for rate control setup and energy. | framerate | expose |
| `MaximumRealTimeFrameRate` | 672 | CFNumber fps | 15.0 / 18.0 | RW | `Y--Y--` | Peak submission rate in realtime mode. | none | internal: set equal to framerate when realtime |
| `BaseLayerFrameRateFraction` | 682 | CFNumber | 11.3 / 14.5 | RW | `--Y--Y` | Fraction of frames in the temporal base layer. | scalabilityMode "L1T2" (0.5) | expose via scalabilityMode; only the low-latency encoders list it here |
| `BaseLayerBitRateFraction` | 693 | CFNumber | 12.0 / 15.0 | RW | `--Y--Y` | Share of the bit rate given to the base layer. | none | internal default |
| `ExpectedDuration` | 702 | CFNumber seconds | 10.8 / 8.0 | RW | `Y--Y--` | Total duration, if known. | none | ignore |
| `BaseLayerFrameRate` | 712 | CFNumber fps | 10.13 / 11.0 | RW | `---Y--` | Base temporal layer rate for hierarchical encoders. | scalabilityMode (alternative form) | ignore; use the fraction key |
| `ReferenceBufferCount` | 722 | CFNumber | 13.0 / 16.0 | RW | `--Y--Y` | Cap on reference frames below the level limit. | none | ignore |
| `CalculateMeanSquaredError` | 733 | CFBoolean | 14.4 / 17.4 | RW | `Y-YY-Y` | Attach MSE per frame (kVTSampleAttachmentKey_QualityMetrics). | none | ignore (diagnostics) |
| `UsingHardwareAcceleratedVideoEncoder` | 822 | CFBoolean | 10.9 / 17.4 | R | `Y--Y--` | True when a hardware encoder was selected. | hardwareAcceleration (result side) | report; unsupported (-12900) on software and low-latency sessions here |
| `UsingGPURegistryID` | 855 | CFNumber | 10.14 / 13.0 | R | `YYYYYY` | eGPU registry ID or NULL. | none | ignore |
| `SupportsBaseFrameQP` | 865 | CFBoolean | 12.0 / 15.0 | R | `--Y--Y` | Whether kVTEncodeFrameOptionKey_BaseFrameQP works. | bitrateMode "quantizer" | use to answer isConfigSupported; only the low-latency encoders list it here |
| `CleanAperture` | 926 | CFDictionary | 10.8 / 8.0 | RW | `YYYYYY` | Clean aperture written to the output description; may scale the source. | width/height vs displayWidth/displayHeight (visible rect) | internal when coded size is larger than the visible size |
| `PixelAspectRatio` | 939 | CFDictionary | 10.8 / 8.0 | RW | `YYYYYY` | Pixel aspect ratio written to the output description. | displayWidth/displayHeight | internal |
| `FieldCount` | 950 | CFNumber | 10.8 / 8.0 | RW | `YYYYYY` | 1 progressive, 2 interlaced. | none | ignore |
| `FieldDetail` | 963 | CFString | 10.8 / 8.0 | RW | `YYYYYY` | Field order. | none | ignore |
| `AspectRatio16x9` | 975 | CFBoolean | 10.8 / 8.0 | RW | `------` | DV only. | none | ignore |
| `ProgressiveScan` | 987 | CFBoolean | 10.8 / 8.0 | RW | `------` | DV only. | none | ignore |
| `ColorPrimaries` | 1000 | CFString | 10.8 / 8.0 | RW | `YYYYYY` | Primaries written to the output description. | colorSpace.primaries | expose (convert from H.273 integers with CVColorPrimariesGetStringForIntegerCodePoint) |
| `TransferFunction` | 1011 | CFString | 10.8 / 8.0 | RW | `YYYYYY` | Transfer function written to the output description. | colorSpace.transfer | expose |
| `YCbCrMatrix` | 1022 | CFString | 10.8 / 8.0 | RW | `YYYYYY` | Matrix written to the output description. | colorSpace.matrix | expose |
| `LogTransferFunction` | 1028 | CFString | 27 / 27 | RW | `YYYYYY` | Apple Log curve identifier; encoding fails if source buffers do not carry exactly this value. | none | ignore |
| `ICCProfile` | 1042 | CFData | 10.8 / 8.0 | RW | `YYYYYY` | ICC profile for the output description. | none | ignore |
| `MasteringDisplayColorVolume` | 1052 | CFData 24 bytes | 10.13 / 11.0 | RW | `YYYYYY` | HDR10 mastering display SEI. | none (HDR metadata is not in VideoEncoderConfig) | host extension, later |
| `ContentLightLevelInfo` | 1062 | CFData 4 bytes | 10.13 / 11.0 | RW | `YYYYYY` | HDR10 content light level SEI. | none | host extension, later |
| `GammaLevel` | 1072 | CFNumber | 10.9 / 8.0 | RW | `YYYYYY` | Gamma written to the description; pixels unchanged. | none | ignore |
| `AlphaChannelMode` | 1084 | CFString enum | 10.15 / 13.0 | RW | `--Y--Y` | Straight or premultiplied alpha; must match the source buffers. | alpha | later, with alpha |
| `PixelTransferProperties` | 1103 | CFDictionary | 10.8 / 8.0 | RW | `YYYYYY` | Configures the VTPixelTransferSession inserted when source frames need conversion or scaling. | none | internal: set the scaling mode when the host lets the session scale |
| `MultiPassStorage` | 1123 | VTMultiPassStorage | 10.10 / 8.0 | RW | `YY-Y--` | Enables multi-pass encoding. | none | ignore in v0 (offline export) |
| `EncoderID` | 1134 | CFString | 10.13 / 11.0 | R | `YYYYYY` | Identifier of the encoder actually chosen. | none | internal: log; tells hardware, software and low-latency encoders apart |
| `RecommendedParallelizationLimit` | 1160 | CFNumber | 14.0 / - | R, macOS only | `Y--Y--` | Suggested number of parallel sessions for segmented encoding (4 for hardware H.264 here). | none | ignore |
| `RecommendedParallelizedSubdivisionMinimumFrameCount` | 1171 | CFNumber | 14.0 / 26.0 | R | `Y--Y--` | Minimum frames per parallel segment. | none | ignore |
| `RecommendedParallelizedSubdivisionMinimumDuration` | 1182 | CMTime dict | 14.0 / 26.0 | R | `Y--Y--` | Minimum duration per parallel segment. | none | ignore |
| `PreserveDynamicHDRMetadata` | 1193 | CFBoolean | 11.0 / 14.0 | W | `YYYYYY` | Keep dynamic HDR metadata from the source buffer instead of regenerating it. | none | ignore |
| `MaxAllowedFrameQP` | 1224 | CFNumber | 12.0 / 15.0 | RW | `Y-YY-Y` | Upper QP bound; the encoder may drop frames to hold it. | none | internal, later (quality floor for screen share) |
| `MinAllowedFrameQP` | 1236 | CFNumber | 13.0 / 16.0 | RW | `Y-YY-Y` | Lower QP bound. | none | ignore |
| `EnableLTR` | 1257 | CFBoolean | 12.0 / 15.0 | RW | `--Y--Y` | Long-term reference frames with acknowledgement tokens. | none | ignore in v0 (RTC loss recovery); only the low-latency encoders list it here |
| `MVHEVCVideoLayerIDs` | 1315 | CFArray | 14.0 / 17.0 | RW | `---Y--` | MV-HEVC layer IDs. | none | ignore |
| `MVHEVCViewIDs` | 1327 | CFArray | 14.0 / 17.0 | RW | `---Y--` | MV-HEVC view IDs. | none | ignore |
| `MVHEVCLeftAndRightViewIDs` | 1339 | CFArray | 14.0 / 17.0 | RW | `---Y--` | Left/right eye view IDs. | none | ignore |
| `HeroEye` | 1350 | CFString | 14.0 / 17.0 | RW | `YYYYYY` | Stereo signalling in the output description. | none | ignore |
| `StereoCameraBaseline` | 1361 | CFNumber | 14.0 / 17.0 | RW | `YYYYYY` | Stereo signalling. | none | ignore |
| `HorizontalDisparityAdjustment` | 1371 | CFNumber | 14.0 / 17.0 | RW | `YYYYYY` | Stereo signalling. | none | ignore |
| `HasLeftStereoEyeView` | 1380 | CFBoolean | 14.0 / 17.0 | RW | `YYYYYY` | Stereo signalling. | none | ignore |
| `HasRightStereoEyeView` | 1389 | CFBoolean | 14.0 / 17.0 | RW | `YYYYYY` | Stereo signalling. | none | ignore |
| `HorizontalFieldOfView` | 1399 | CFNumber millidegrees | 14.4 / 17.4 | RW | `YYYYYY` | Immersive signalling. | none | ignore |
| `ProjectionKind` | 1408 | CFString enum | 15.0 / 18.0 | RW | `YYYYYY` | Rectilinear, Equirectangular, HalfEquirectangular, ParametricImmersive, AppleImmersiveVideo (27.0). | none | ignore |
| `ViewPackingKind` | 1421 | CFString enum | 15.0 / 18.0 | RW | `YYYYYY` | SideBySide, OverUnder. | none | ignore |
| `CameraCalibrationDataLensCollection` | 1446 | CFArray of CFDictionary | 26.0 / 26.0 | RW | `YYYYYY` | Per-lens calibration (13 sub-keys, lines 1454-1560). | none | ignore |
| `SuggestedLookAheadFrameCount` | 1576 | CFNumber | 15.0 / - | RW, macOS only | `Y--Y--` | Look-ahead window; adds latency; ignored with low-latency rate control. String value "LookAheadFrames". | latencyMode "quality" (tuning) | internal: 0 for realtime |
| `SpatialAdaptiveQPLevel` | 1588 | CFNumber | 15.0 / - | RW, macOS only | `Y--Y--` | -1 default (encoder may adapt QP per block), 0 disable. The header defines no temporal counterpart. | none | ignore |
| `ConstantQualityFactor` | 1602 | CFNumber 0.0..1.0 | 27.0 / 27.0 | RW | `Y--Y--` | Consistent-quality rate control. | none (closest: bitrateMode "quantizer") | later |
| `SupportedPresetDictionaries` | 1616 | CFDictionary | 26.0 / 26.0 | R | `Y-YY-Y` | Preset name -> property set (HighQuality, Balanced, HighSpeed, VideoConferencing, ConsistentQuality). | latencyMode / bitrateMode (as a source of defaults) | internal: read the presets instead of hard-coding tuning |

Specification keys (passed to `VTCompressionSessionCreate`):

| Key | Line | Type | Since macOS / iOS | What it does [V-hdr] | WebCodecs field | Design |
|---|---|---|---|---|---|---|
| `kVTVideoEncoderSpecification_EncoderID` (`VTCompressionSession.h`) | 100 | CFString | 10.8 / 8.0 | Selects one encoder from `VTCopyVideoEncoderList` | none | internal: pin an encoder when the host has a reason |
| `kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder` | 792 | CFBoolean, default true | 10.9 / 17.4 | False forbids hardware | `hardwareAcceleration: "prefer-software"` | expose |
| `kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder` | 811 | CFBoolean | 10.9 / 17.4 | Create fails if no hardware; "resources ... are busy" is a listed reason | `hardwareAcceleration: "prefer-hardware"` | expose |
| `kVTVideoEncoderSpecification_RequiredEncoderGPURegistryID` | 832 | CFNumber | 10.14 / 13.0 | Pin a GPU | none | ignore |
| `kVTVideoEncoderSpecification_PreferredEncoderGPURegistryID` | 845 | CFNumber | 10.14 / 13.0 | Prefer a GPU | none | ignore |
| `kVTVideoEncoderSpecification_EnableLowLatencyRateControl` | 1212 | CFBoolean | 11.3 / 14.5 | Selects a low-latency encoder: infinite GOP, no reordering or look-ahead, High profiles only, temporal layers (`:1201-1205`) | `latencyMode: "realtime"`, `scalabilityMode` | expose through `latencyMode`. [V-run] it selects a **different encoder** (`...h264.rtvc`, `...hevc.rtvc`) with a different property set, and that encoder drops frames |

Per-frame keys (the `frameProperties` dictionary of `EncodeFrame`):

| Key | Line | Since | What it does [V-hdr] | WebCodecs | Design |
|---|---|---|---|---|---|
| `kVTEncodeFrameOptionKey_ForceKeyFrame` | 880 | 10.8 / 8.0 | Force a key frame; "it may not be possible for the encoder to accomodate all requests" | `encode(frame, {keyFrame: true})` | expose; verify on output and report what happened |
| `kVTEncodeFrameOptionKey_BaseFrameQP` | 910 | 12.0 / 15.0 | Fixed QP for this frame; "must be set for all frames in a session"; turns rate control off (`:892-902`) | `encode(frame, {avc: {quantizer}})` with `bitrateMode: "quantizer"` | expose only when `SupportsBaseFrameQP` reads true |
| `kVTEncodeFrameOptionKey_AcknowledgedLTRTokens` | 1272 | 12.0 / 15.0 | Tokens of long-term reference frames the receiver has | none | ignore in v0 |
| `kVTEncodeFrameOptionKey_ForceLTRRefresh` | 1287 | 12.0 / 15.0 | Refresh from an acknowledged LTR instead of an IDR | none | ignore in v0 |

Attachments the encoder puts on output samples: `kVTSampleAttachmentKey_RequireLTRAcknowledgementToken` (1302),
`kVTSampleAttachmentKey_QualityMetrics` (743) with `LumaMeanSquaredError`, `ChromaBlueMeanSquaredError`,
`ChromaRedMeanSquaredError` (754-776) [V-hdr].

Value constants [V-hdr]: 55 `kVTProfileLevel_*` names (436-493: HEVC Main, Main10, Main42210, Monochrome,
Monochrome10; H.264 Baseline, ConstrainedBaseline, Main, Extended, High, ConstrainedHigh at levels 1.3 to 5.2 and
AutoLevel; MPEG-4 and H.263); `kVTHDRMetadataInsertionMode_{None, Auto, RequestSDRRangePreservation}` (521-523);
`kVTH264EntropyMode_{CAVLC, CABAC}` (539-540); `kVTAlphaChannelMode_{StraightAlpha, PremultipliedAlpha}` (1085-1086);
`kVTHeroEye_*`, `kVTProjectionKind_*`, `kVTViewPackingKind_*` (1351-1423); 13 camera-calibration sub-keys and their
values (1454-1560); `kVTQPModulationLevel_{Default = -1, Disable = 0}` (1590-1591); `kVTUnlimitedFrameDelayCount = -1`
(581); five `kVTCompressionPreset_*` names (1628-1675).

**The header has no temporal adaptive-QP key.** The only adaptive-QP key is `SpatialAdaptiveQPLevel` (1588)
[V-hdr, `grep` for `AdaptiveQP` over `VT:`].

Added in the macOS 26 SDK [V-hdr]: `VariableBitRate`, `VBVMaxBitRate`, `VBVBufferDuration`,
`VBVInitialDelayPercentage`, `SupportedPresetDictionaries`, the presets `HighQuality`, `Balanced`, `HighSpeed`,
`VideoConferencing`, `kVTHDRMetadataInsertionMode_RequestSDRRangePreservation`,
`CameraCalibrationDataLensCollection` and its sub-keys, the `kVTHeroEye_*`, `kVTProjectionKind_*` and
`kVTViewPackingKind_*` values, and on the decode side the two `kVTDecodeFrameOptionKey_ContentAnalyzer*` keys.
Added in the macOS 27 SDK: `ConstantQualityFactor` (1602), `LogTransferFunction` (1028),
`kVTCompressionPreset_ConsistentQuality` (1675), `kVTProjectionKind_AppleImmersiveVideo` (1413).

What the encoders actually reported [V-run]:

- Three different encoders answer for one codec, with different property sets: hardware (`ave.avc`, 140 keys),
  software (`h264`, 71 keys), low-latency (`h264.rtvc`, 114 keys). HEVC: `ave.hevc` 169, `hevc.vcp` 91, `hevc.rtvc` 114.
- `SupportsBaseFrameQP`, `EnableLTR`, `BaseLayerFrameRateFraction`, `BaseLayerBitRateFraction`,
  `ReferenceBufferCount` are listed **only** by the low-latency encoders. So per-frame QP and `L1T2` need the
  low-latency specification key on this machine.
- `ConstantBitRate`, `VariableBitRate`, the VBV keys, `ConstantQualityFactor`, `PrioritizeEncodingSpeedOverQuality`,
  `MaximumRealTimeFrameRate`, `SuggestedLookAheadFrameCount`, `SpatialAdaptiveQPLevel`, `AllowOpenGOP` are listed only
  by the hardware encoders.
- `MaxFrameDelayCount` is listed read-only by the hardware encoders (value 3); a set returns -12900, not -12901.
- `UsingHardwareAcceleratedVideoEncoder` is readable only on the hardware encoders; on software and low-latency
  sessions the read returns -12900. Absence must be read as "not known to be hardware", and `EncoderID` is the
  reliable discriminator.
- Presets, hardware H.264 and HEVC:
  ```
      Balanced: AllowFrameReordering=1 LookAheadFrames=4 PrioritizeEncodingSpeedOverQuality=0 VBVBufferDuration=2.5 VBVInitialDelayPercentage=90 VBVMaxBitRate=9000000 VariableBitRate=6000000
      HighQuality: AllowFrameReordering=1 LookAheadFrames=16 PrioritizeEncodingSpeedOverQuality=0 VBVBufferDuration=4 VBVInitialDelayPercentage=90 VBVMaxBitRate=9000000 VariableBitRate=6000000
      HighSpeed: AllowFrameReordering=1 AverageBitRate=6000000 PrioritizeEncodingSpeedOverQuality=1
      ConsistentQuality: ConstantQualityFactor=0.5 LookAheadFrames=8 VBVBufferDuration=4 VBVInitialDelayPercentage=90 VBVMaxBitRate=12000000
      VideoConferencing (low-latency sessions only): AverageBitRate=6000000 EnableLTR=1 RealTime=1
  ```
- Supported `ProfileLevel` values, hardware HEVC: `HEVC_Main_AutoLevel, HEVC_Main10_AutoLevel, HEVC_Main444_AutoLevel,
  HEVC_Main44410_AutoLevel, HEVC_Main42210_AutoLevel, HEVC_Monochrome_AutoLevel, HEVC_Monochrome10_AutoLevel,
  HEVC_MainStill_AutoLevel` (three of these have no header constant). Quirk: the low-latency HEVC session lists only
  H.264 profile names while its current value reads `HEVC_Main_AutoLevel`.
- Encoder input formats (`VideoEncoderPixelBufferAttributes`, hardware H.264): 35, all 8-bit, including
  `420v, 420f, 422v, 422f, 444v, 444f, L008` and the compressed variants. BGRA is not among them, yet a BGRA frame
  encodes (a hidden transfer).

## 4. VTErrors.h, complete, with a portable class per code

The header gives the constants and almost no prose: of 45 names only five carry a comment: four
cross-references to older codes ("c.f. -8969") and one "deprecated" [V-hdr] `VTErrors.h:29-73`. The class column is
therefore **[I]** unless the evidence column says [V-run] or [V-hdr].

Classes: **drop** = bad data, drop the frame, keep the session; **lost** = session lost, make a new one and resume at
a key frame; **retry** = not available now, retry later; **unsupported** = fall back (other decoder, other path, or
answer "not supported"); **fatal** = close the codec with an error.

| Code | Name (line) | Class | Reasoning / evidence |
|---|---|---|---|
| -12900 | `kVTPropertyNotSupportedErr` (29) | unsupported (that property only) | [V-run] unknown key; also `ThreadCount` on hardware, `MaxFrameDelayCount` on hardware H.264. Skip the property; never surface |
| -12901 | `kVTPropertyReadOnlyErr` (30) | unsupported (that property only) | [V-run] setting `NumberOfFramesBeingDecoded`. A host bug if it happens on an allow-listed key |
| -12902 | `kVTParameterErr` (31) | fatal at the call site; unsupported at `configure` | [V-run] handler/callback style mismatch; and, asynchronously from the encoder, HDR session with untagged frames and HEVC 16384x8640 |
| -12903 | `kVTInvalidSessionErr` (32) | **lost** | [V-run] any call after `Invalidate`; also `BeginPass` without multi-pass storage. From a live session it means the session was revoked (`apple.md` 2.6) [I] |
| -12904 | `kVTAllocationFailedErr` (33) | retry once, then fatal | [I] |
| -12905 | `kVTPixelTransferNotSupportedErr` (34) | unsupported | [V-hdr] named as the typical `TransferImage` failure (`VTPixelTransferSession.h:102`); fall back to a host conversion |
| -12906 | `kVTCouldNotFindVideoDecoderErr` (35) | unsupported | [V-run] `'vp08'`; `'mp4v'` + RequireHardware; `'av01'` with hardware disabled |
| -12907 | `kVTCouldNotCreateInstanceErr` (36) | retry, then unsupported | [I] Chromium retries on it (`apple.md` section 3) |
| -12908 | `kVTCouldNotFindVideoEncoderErr` (37) | unsupported | [V-run] `'av01'` and `'vp09'` encoders |
| -12909 | `kVTVideoDecoderBadDataErr` (38) | **drop** | [V-run] hardware H.264: randomised payload, truncated sample, absurd NAL length, non-key first frame, HEVC bytes, 16 zero bytes. The same session then decoded a good key frame with status 0 |
| -12910 | `kVTVideoDecoderUnsupportedDataFormatErr` (39) | unsupported | [I] |
| -12911 | `kVTVideoDecoderMalfunctionErr` (40) | lost | [I] (FFmpeg and Nauta recreate on it, `apple.md` 2.6) |
| -12912 | `kVTVideoEncoderMalfunctionErr` (41) | lost (recreate, force a key frame) | [I] |
| -12913 | `kVTVideoDecoderNotAvailableNowErr` (42) | **retry** | [I] |
| -12914 | `kVTImageRotationNotSupportedErr` (43, deprecated), `kVTPixelRotationNotSupportedErr` (44) | unsupported | [I] |
| -12915 | `kVTVideoEncoderNotAvailableNowErr` (45) | **retry** | [I] |
| -12916 | `kVTFormatDescriptionChangeNotSupportedErr` (46) | lost, without data loss: flush, new session, resubmit the same chunk | [V-run] returned synchronously by `DecodeFrame`, no callback, for a description the session cannot accept |
| -12917 | `kVTInsufficientSourceColorDataErr` (47) | unsupported (colour conversion) | [I] |
| -12918 | `kVTCouldNotCreateColorCorrectionDataErr` (48) | unsupported (colour conversion) | [I] |
| -12919 | `kVTColorSyncTransformConvertFailedErr` (49) | unsupported (colour conversion) | [I] |
| -12210 | `kVTVideoDecoderAuthorizationErr` (50) | fatal | [I] |
| -12211 | `kVTVideoEncoderAuthorizationErr` (51) | fatal | [I] |
| -12212 | `kVTColorCorrectionPixelTransferFailedErr` (52) | unsupported (retry the transfer without colour properties) | [I] |
| -12213 | `kVTMultiPassStorageIdentifierMismatchErr` (53) | fatal (multi-pass only; not reachable in v0) | [I] |
| -12214 | `kVTMultiPassStorageInvalidErr` (54) | fatal (multi-pass only) | [I] |
| -12215 | `kVTFrameSiloInvalidTimeStampErr` (55) | fatal (frame silo only) | [V-hdr] `VTFrameSilo.h:85` |
| -12216 | `kVTFrameSiloInvalidTimeRangeErr` (56) | fatal (frame silo only) | [V-hdr] `VTFrameSilo.h:99` |
| -12217 | `kVTCouldNotFindTemporalFilterErr` (57) | unsupported | [I] |
| -12218 | `kVTPixelTransferNotPermittedErr` (58) | fatal for that `copyTo` (no fallback may read the pixels) | [I] presumably protected content |
| -12219 | `kVTColorCorrectionImageRotationFailedErr` (59) | unsupported | [I] |
| -17690 | `kVTVideoDecoderRemovedErr` (60) | lost | [I] |
| -17691 | `kVTSessionMalfunctionErr` (61) | lost | [I] |
| -17692 | `kVTVideoDecoderNeedsRosettaErr` (62) | unsupported | [I] |
| -17693 | `kVTVideoEncoderNeedsRosettaErr` (63) | unsupported | [I] |
| -17694 | `kVTVideoDecoderReferenceMissingErr` (64) | drop | [I] WebKit treats it as recoverable (`apple.md` 2.6). [V-run] it was **not** what the hardware H.264 decoder returned for a missing reference; that was -12909 |
| -17695 | `kVTVideoDecoderCallbackMessagingErr` (65) | lost | [I] |
| -17696 | `kVTVideoDecoderUnknownErr` (66) | lost once, fatal if it repeats | [I] |
| -17697 | `kVTExtensionDisabledErr` (67) | unsupported | [V-hdr] `VTUtilities.h:71` (Media Extension found but disabled) |
| -17698 | `kVTVideoEncoderMVHEVCVideoLayerIDsMismatchErr` (68) | fatal (stereo only) | [I] |
| -17699 | `kVTCouldNotOutputTaggedBufferGroupErr` (69) | fatal (multi-image only) | [I] |
| -19510 | `kVTCouldNotFindExtensionErr` (70) | unsupported | [V-hdr] `VTUtilities.h:71`: the normal "no extension is used" answer |
| -19511 | `kVTExtensionConflictErr` (71) | unsupported | [I] |
| -19512 | `kVTVideoEncoderAutoWhiteBalanceNotLockedErr` (72) | fatal (Apple Log capture only) | [I] |
| -19513 | `kVTLogTransferFunctionMismatchErr` (73) | fatal at `configure` | [I] by name; the related rule is [V-hdr] `VTCompressionProperties.h:1027` |

Codes that came out of VideoToolbox calls and are **not** in `VTErrors.h` [V-run]:

| Code | Where | Class |
|---|---|---|
| -8969 | Software H.264 decoder, every bad-data case. `VTErrors.h:38` cross-references it ("c.f. -8969") | **lost**, not drop: the session then failed a good key frame with -8969 too, in five of five cases |
| -666 | Software H.264 decoder given an HEVC access unit; the session recovered on the next good key frame | drop |
| -12780 | `VTSessionSetProperty` with a value of the wrong CF type | host bug |
| -10279 | Hardware-path H.264 encode at 16384x8640, in the output callback | unsupported |
| -6680 | `CVPixelBufferCreate` for `kCVPixelFormatType_32RGBA` (CoreVideo, not VideoToolbox) | unsupported |

Two consequences. First, the map must have a default arm: an unknown negative status from a decode callback is
"lost" (recreate once, then fatal), never a panic. Second, the class of -12909 depends on the decoder: the hardware
decoder survives it, the software decoder (reporting -8969) does not.

Info flags (not errors) [V-hdr] `VTErrors.h:103-136`: `kVTDecodeInfo_Asynchronous` (1<<0), `FrameDropped` (1<<1),
`ImageBufferModifiable` (1<<2), `SkippedLeadingFrameDropped` (1<<3: leading frames after a seek to a sync frame that
cannot be decoded "due to missing references"; `FrameDropped` is set too), `FrameInterrupted` (1<<4: "decoded
successfully but the decoded content was not provided ... may either be NULL or contain only black pixels").
`kVTEncodeInfo_Asynchronous` (1<<0), `kVTEncodeInfo_FrameDropped` (1<<1). The last two decode flags are not in
`apple.md`; `FrameInterrupted` means a status-0 callback can carry a black frame, which the host should drop.

## 5. CoreMedia input side

### 5.1 Building the CMSampleBuffer for one access unit

1. **Format description**, once per `configure`:
   `CMVideoFormatDescriptionCreate(alloc, codecType, width, height, extensions, &out)`; "All input parameters are
   copied (the extensions are deep-copied)" [V-hdr] `CM:CMFormatDescription.h:1196-1200`. The configuration record goes
   in `kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms`, "a CFDictionary mapping CFStrings of the
   four-char-code atom types to either CFDatas containing the atom payload or ... CFArrays of CFData"
   [V-hdr] `CM:CMFormatDescription.h:256-260`. For H.264 and HEVC there are also
   `CMVideoFormatDescriptionCreateFromH264ParameterSets` (SPS, PPS, SPS extension; NAL length 1, 2 or 4) and
   `...FromHEVCParameterSets` (VPS, SPS, PPS, prefix and suffix SEI) [V-hdr] `CM:CMFormatDescription.h:1237-1280`.
   Nothing equivalent exists for VP9 or AV1. [V-run] a hand-built 12-byte `vpcC` and a 17-byte `av1C` (4 bytes plus a
   13-byte sequence header OBU) were both accepted: `CMVideoFormatDescriptionCreate('vp09' + vpcC[12 bytes]) -> 0`,
   `('av01' + av1C[17 bytes]) -> 0`, and sessions were created with hardware true. No VP9 or AV1 frame was decoded.
2. **Block buffer** holding the bytes (5.2).
3. **Sample buffer**: `CMSampleBufferCreateReady(alloc, blockBuffer, formatDescription, 1, 1, &timing, 1, &size, &out)`
   [V-hdr] `CM:CMSampleBuffer.h:436-460` (macOS 10.10 / iOS 8). `CMSampleTimingInfo` is
   `{duration, presentationTimeStamp, decodeTimeStamp}`; the decode timestamp "can be set to kCMTimeInvalid" for
   in-order streams [V-hdr] `CM:CMSampleBuffer.h:141-152`.
   `CMTime` is `{int64 value, int32 timescale, flags, epoch}` [V-hdr] `CM:CMTime.h:89-99`, so a WebCodecs microsecond
   timestamp is `{value, 1000000, kCMTimeFlags_Valid, 0}` with no rounding. [V-run] the callback returned the PTS
   bit-for-bit (`pts=0/30000`, `1001/30000`).
4. **Per-sample attachments**: `CMSampleBufferGetSampleAttachmentsArray(sbuf, true)` returns an array of mutable
   dictionaries, one per sample [V-hdr] `CM:CMSampleBuffer.h:1493`. Keys [V-hdr] `CM:CMSampleBuffer.h:1504-1520`:

   | Key | Meaning in the header | Effect on a VTDecompressionSession [V-run] | Host use |
   |---|---|---|---|
   | `kCMSampleAttachmentKey_NotSync` | "absence of this key implies Sync" | not isolated | set on delta chunks (`type: "delta"`) |
   | `kCMSampleAttachmentKey_DependsOnOthers` | true for non-I frames, false for I frames, absent if unknown | not isolated | set true on delta chunks |
   | `kCMSampleAttachmentKey_IsDependedOnByOthers` | false marks a droppable frame (`:1516`) | not isolated | leave absent; the guest does not know |
   | `kCMSampleAttachmentKey_DisplayImmediately` | CFBoolean | **none**: image delivered as usual | do not use |
   | `kCMSampleAttachmentKey_DoNotDisplay` | CFBoolean | **none**: image delivered as usual | do not use; use `kVTDecodeFrame_DoNotOutputFrame` |
   | `kCMSampleAttachmentKey_HEVCTemporalLevelInfo` and the other HEVC sample-group keys (1551-1575) | temporal layer info | not run | later, with `TemporalLevelLimit` |

5. **Buffer-level attachments** (`CMSetAttachment` on the sample buffer) [V-hdr] `CM:CMSampleBuffer.h:1524-1700`:
   `kCMSampleBufferAttachmentKey_TrimDurationAtStart` ("removed at the beginning of the sample buffer, after
   decoding"; a CMTime as a dictionary, `:1596-1610`), `TrimDurationAtEnd`, `ResetDecoderBeforeDecoding`,
   `DrainAfterDecoding`, `EmptyMedia`, and others meant for the queued renderers. [V-run] `TrimDurationAtStart`
   shifts the PTS and shortens the duration the VT callback reports (`pts=500/30000 dur=501/30000`). It is an audio
   priming tool; the host must not attach it to video.

A sample buffer may hold several access units (`numSamples > 1` with a size array); VideoToolbox then calls back
once per unit with the same refcon [V-hdr] `VTDecompressionSession.h:175-176`, [V-run] three callbacks. The host
should submit one access unit per sample buffer so that one chunk id maps to one callback.

### 5.2 Can the block buffer reference guest memory without a copy?

The API allows it [V-hdr] `CM:CMBlockBuffer.h:194-206`:

- `CMBlockBufferCreateWithMemoryBlock(structureAllocator, memoryBlock, blockLength, blockAllocator, customBlockSource,
  offsetToData, dataLength, flags, &out)`. With a non-NULL `memoryBlock`, "the block will be used and will be
  deallocated when the new CMBlockBuffer is finalized".
- `blockAllocator`: with a non-NULL block, "this allocator will be used to deallocate it if provided. Passing NULL
  will cause the default allocator ... to be used. **Pass kCFAllocatorNull if no deallocation is desired.**"
  So passing NULL with caller memory makes CoreMedia `free` memory it does not own.
- `customBlockSource`: `{version, AllocateBlock, FreeBlock, refCon}`; `FreeBlock` "will be called once when the
  CMBlockBuffer is disposed"; the struct is copied and need not outlive the call (`:122-132`).

The lifetime demand, as stated by the headers: the memory must stay valid and unchanged until the block buffer's
last reference is released, and a block buffer is a retainable CF object that any consumer may retain. No header
says when a decompression session lets go.

What VideoToolbox did here [V-run, `p2_decode_api` section C; H.264, 30 frames; the block is poisoned with `0xAB`
when `FreeBlock` runs, or overwritten by the caller immediately after `DecodeFrame` returns]:

```
  hw async, custom FreeBlock               outputs=30 errs=0 pixel-identical-to-baseline=30 differing=0
                                           FreeBlock: at our CFRelease (VT kept no reference)=30, VT held it past DecodeFrame return=0 (freed before that frame's output=0, after=0), not yet freed after Wait=0, FreeBlock on caller thread=30/30
                                           frames whose block was freed (and poisoned) BEFORE their own output callback ran: 30/30
  sw async, custom FreeBlock               outputs=30 errs=0 pixel-identical-to-baseline=30 differing=0
                                           FreeBlock: at our CFRelease (VT kept no reference)=30, VT held it past DecodeFrame return=0 ...
  hw async, kCFAllocatorNull + overwrite   outputs=30 errs=0 pixel-identical-to-baseline=30 differing=0
  sw sync, kCFAllocatorNull + overwrite    outputs=30 errs=0 pixel-identical-to-baseline=30 differing=0
```

- In every mode (hardware and software, synchronous, asynchronous, asynchronous + temporal) VideoToolbox held **no**
  reference to the block buffer once `DecodeFrame` had returned: the caller's own release was the last one, 30 of 30
  times, and `FreeBlock` ran on the caller's thread.
- With the hardware decoder in asynchronous mode all 30 blocks were freed and poisoned before their frame's output
  callback ran, and all 30 outputs were pixel-identical to the baseline. The compressed bytes had been consumed
  before `DecodeFrame` returned.

So, on this OS and chip, for H.264, a block buffer over caller memory needs that memory only for the duration of the
`DecodeFrame` call. This is behaviour, not contract.

For the Wasm case: the decode import runs with the guest blocked in the call, so the linear memory cannot be freed
by the guest during it; it could only move if another guest thread grows the memory, and a shared (threaded) memory
is not relocated on growth [I]. A zero-copy block over guest memory for the duration of the import is therefore
workable, with `FreeBlock` as the tripwire: if it has not fired by the time the host has released its references,
some component retained the sample and the bytes must be considered borrowed. The safe default remains one host copy
into a pooled, host-owned block (`CMBlockBufferCreateWithMemoryBlock` with a NULL block and
`kCMBlockBufferAssureMemoryNowFlag`, then `CMBlockBufferReplaceDataBytes`), which is what `native-media.rs` does.
The copy is a `memcpy` of the access unit; the measured rate on this machine was 3.1 MB in 0.048 ms (section 1.1), so
even a 1 MB key frame costs about 15 microseconds [I, scaled from that figure].

The encode direction is the opposite [V-run]: after `VTCompressionSessionEncodeFrame` returned, a pixel buffer
wrapped around `malloc` memory had retain count 2 and no output had been emitted. The encoder keeps the frame, as the
header says it will. Guest pixels must be copied (converted) into a host-owned IOSurface before the import returns.

## 6. What VideoToolbox does not give, and the host must add

| WebCodecs-shaped need | What VideoToolbox offers | Evidence | Host work |
|---|---|---|---|
| Output in presentation order | Nothing. "will not necessarily be called in display order" | [V-hdr] `VTDecompressionSession.h:59, 198`; [V-run] decode order in all ten combinations, with or without `EnableTemporalProcessing` | A reorder queue keyed by PTS. Depth from the SPS (`max_num_reorder_frames` / `sps_max_num_reorder_pics`) or a conservative bound; flush empties it |
| `decodeQueueSize` / `encodeQueueSize` and the `dequeue` event | `NumberOfFramesBeingDecoded`, `NumberOfPendingFrames`: polled, in-codec only, no notification | [V-hdr] `VTDecompressionProperties.h:105`, `VTCompressionProperties.h:92`; [V-run] 0 in synchronous mode, at most 4 in hardware async | A host counter: +1 on accept, -1 when the callback for that refcon arrives (image, drop or error). Exactly one callback per submitted frame was observed |
| Back pressure | None documented. `DecodeFrame` blocks when the decoder is busy | [V-run] 20 to 27 of 30 async calls saw a callback arrive before they returned (varies run to run) | Bound in-flight submissions (4 matches what the hardware held), and never call `DecodeFrame` on a thread the guest waits on |
| `reset` (drop everything in flight) | No call. `Invalidate` tears down; `WaitForAsynchronousFrames` only drains | [V-hdr] function list, section 2.1 | A generation number in the refcon: bump it, discard callbacks from older generations, and create a new session (or keep it and require a key frame) |
| `description` parsing | H.264 and HEVC only: parameter-set constructors and getters | [V-hdr] `CM:CMFormatDescription.h:1244, 1267, 1296, 1320` | Pass `avcC` / `hvcC` bytes straight through as an extension atom. VP9: WebCodecs has no description, so synthesise a `vpcC` from the codec string. AV1: pass `av1C`, and add the sequence header if the page gave none (need not established here) |
| Annex B input and output | Nothing: no header in VideoToolbox or CoreMedia mentions Annex B or start codes | [V-hdr] `grep -rli "annex.\?b\|start code"` over `VT:` and `CM:` returns nothing; [V-run] encoder output is length-prefixed with parameter sets out of band | Host converts both ways: start codes to 4-byte lengths on input and extracts in-band SPS/PPS into a new format description; the reverse for `avc: {format: "annexb"}` output, prepending parameter sets on key frames |
| Capability by profile, level, resolution, frame rate | Decoders: one boolean per codec type (`VTIsHardwareDecodeSupported`) and `VTIsStereoMVHEVCDecodeSupported`; no decoder list. Encoders: `VTCopyVideoEncoderList` and, per size, `VTCopySupportedPropertyDictionaryForEncoder` with a `ProfileLevel` value list | [V-hdr] `VTDecompressionSession.h:331`, `VTVideoEncoderList.h:30, 60`; no `VTCopyVideoDecoderList` in the headers | A host table per codec (profiles, bit depths, maximum size) seeded from engines' tables (`apple.md` 2.7), refined by `VTIsHardwareDecodeSupported` and the encoder list |
| A trustworthy "this configuration works" | Session creation, which is **not** validation | [V-run] `'avc1'` with no `avcC` creates; a 16384x8640 encoder creates and prepares; 1281x721 becomes 1280x720; 8K H.264 silently uses a non-hardware encoder; an AV1 session without a sequence header creates | `isConfigSupported` = table + create. `configure` success is provisional until the first output; the first-frame failure must map to a clean "unsupported" close, not a generic decode error |
| Key-frame discipline | None. A delta frame first is just "bad data" [REFUTED, see Verification] | [V-run] -12909 (hardware), -8969 (software) | Host rejects a delta chunk after `configure` / `flush` / `reset` before it reaches VideoToolbox, as WebCodecs requires |
| Orientation | Nothing in the decoder; a separate rotation session | [V-hdr] `VTPixelRotationSession.h` | Carry `rotation` / `flip` as frame metadata from the container; bake only in `copyTo` if asked |
| Colour for untagged streams | A guess, marked with an undocumented key | [V-run] `ColorInfoGuessedBy = VideoToolbox`, BT.709 at 720p | Prefer the page's `colorSpace`; otherwise keep the guess; always pass H.273 integers out |
| Timestamps in the ABI's unit | `CMTime` rational | [V-hdr] `CM:CMTime.h:89-99` | Convert microseconds to `{value, 1000000}` on the way in and read `value` back; keep durations in a side table keyed by refcon if `CMTime` invalid is passed |
| GPU import | Nothing: IOSurface-backed buffers come out, and that is all | [V-hdr] no Metal texture type in any `VT:` header except the frame processor's command buffer | `CVPixelBufferGetIOSurface` and the wgpu import, per the sibling `zero-copy` report |
| Clock, A/V sync, frame scheduling | Nothing | [V-hdr] no `CMTimebase` or `CMClock` in any `VT:` header | Entirely the host's (or the guest's) |

## Implications for the wasmer-media design

1. **CONFIRMS `apple.md` implication 3; settles its open question 2.** The host must reorder.
   `kVTDecodeFrame_EnableTemporalProcessing` does not produce display order for hardware H.264, hardware HEVC or
   software H.264 on this machine (section 2.1). Do not set that flag at all: it only licenses the decoder to
   withhold frames until `FinishDelayedFrames` (`VTErrors.h:90-94`), which helps nobody.
2. **EXTENDS implication 4.** The output callback is on a foreign thread even in synchronous mode (0 of 30 on the
   caller). The Rust callback must be `Send`, must not take any lock the submitting thread holds across
   `DecodeFrame`, and should only push `(refcon, status, flags, retained buffer, pts)` into a channel. Use
   asynchronous decode and cap in-flight submissions at 4; the software decoder will simply behave synchronously.
3. **EXTENDS the queue-size part of implication 4.** Exactly one callback per submitted frame was observed for
   success, error, `DoNotOutputFrame` and `OnlyTheseFrames` drops (sections 2.1, 3.1). That makes a host-side
   `decodeQueueSize` exact: increment on accept, decrement on callback. Do not derive it from
   `NumberOfFramesBeingDecoded`.
4. **CORRECTS `apple.md` implication 10** ("for certainty try a session create"). Creation is not validation
   (section 6, row "trustworthy"). `isConfigSupported` should combine a host capability table with a create, and the
   ABI needs a distinct "configuration rejected on first use" outcome so a late failure (first frame: -12909,
   -12902, -10279) is reported as unsupported rather than as corrupt data.
5. **CORRECTS `apple.md` 2.1** [UNSUPPORTED, see Verification] (the community report that an `av1C` without a sequence header fails session creation
   with -12911). Here a 4-byte `av1C` created a hardware session (section 2.1, first row). Whether decode then works
   is still open, so the host should still append the sequence header when it has one.
6. **PARTLY ANSWERS `apple.md` open question 1.** [UNSUPPORTED, see Verification] The public way to ask for software AV1
   (`EnableHardwareAcceleratedVideoDecoder = false`) fails with -12906 on a machine that has AV1 hardware. Nothing
   here shows a public route to the system's software AV1 decoder, which strengthens implication 11 (bundle dav1d).
7. **EXTENDS implication 12 (error model).** Use the five classes of section 4 with a default arm. Three specifics:
   (a) hardware -12909 is "drop" and the session survives; (b) the software H.264 decoder reports -8969 and stays
   broken, so "bad data" from a software session is "lost"; (c) a missing reference arrived as -12909, not -17694,
   so the host cannot tell "corrupt" from "needs a key frame" by code [REFUTED, see Verification] and should enforce key-frame-first itself.
8. **ANSWERS `apple.md` open question 9.** VideoToolbox kept no reference to the sample's block buffer after
   `DecodeFrame` returned, in any mode, and had consumed the bytes by then (section 5.2). The ABI can therefore let
   `decode` take a pointer and length into guest memory with the contract "valid until the import returns" and no
   more. Implement it with a copy first; a zero-copy block with a `FreeBlock` tripwire is a measured optimisation
   for later, not a design constraint. The **encode** import is different: pixels are retained past the call, so
   they must be copied into a host IOSurface before returning.
9. **EXTENDS implication 5 (frames are handles).** Decoder output is read-only unless
   `kVTDecodeInfo_ImageBufferModifiable` is set (`VTDecompressionSession.h:75-77`). A frame handle must never expose
   a writable mapping of the decoder's buffer; `copyTo` and a GPU import are the only reads. `FrameInterrupted`
   (status 0, black or NULL image) should be dropped by the host.
10. **NEW: `copyTo` and the CPU fallback are one VTPixelTransferSession call** (section 1.1): wrap the guest
    destination range in a `CVPixelBuffer` for the duration of the call, transfer, unwrap. Offer NV12, I420, P010
    and BGRA as destination formats on Apple; `RGBA` needs a host swizzle because CoreVideo cannot allocate it.
    Keep one session per conversion shape and never mutate a used session (a changed `ScalingMode` is silently
    ignored). Always tag the source with its matrix. Never ask the decoder itself for a converted format
    (`PixelBufferPoolIsShared` goes false): decode native, convert on demand.
11. **NEW: never call `VTSessionCopySupportedPropertyDictionary` on a `VTPixelRotationSession`** (process abort,
    section 1.2), and more generally treat the supported-property dictionary as a key-presence test only
    (section 2.3). The host sets properties from a fixed allow-list and treats -12900 as "skip".
12. **CORRECTS the `latencyMode` row of `apple.md` section 3.** `MaxFrameDelayCount` cannot be set on the hardware
    encoders (-12900; listed read-only, value 3). `AllowFrameReordering = false` with `RealTime = true` already gives zero
    pending frames on hardware H.264 and HEVC. `EnableLowLatencyRateControl` is not a tuning flag: it swaps in another
    encoder (`*.rtvc`) with a different property set, no `UsingHardwareAcceleratedVideoEncoder` property, and
    frame dropping. Map `latencyMode: "realtime"` to reordering off + `RealTime` + `PrioritizeEncodingSpeedOverQuality`
    on the normal hardware encoder, and reserve the low-latency encoder for configurations that need what only it
    lists.
13. **EXTENDS the `scalabilityMode` and `quantizer` rows.** `BaseLayerFrameRateFraction`, `EnableLTR` and
    `SupportsBaseFrameQP` are listed only by the low-latency encoders here. `isConfigSupported` for `L1T2` or
    `bitrateMode: "quantizer"` must create a low-latency session and read those keys, not assume them.
14. **CONFIRMS and makes concrete the encoder output path.** Output is length-prefixed with parameter sets only in
    the format description, and the `avcC` / `hvcC` record is available verbatim as an extension atom
    (section 2.2). The host emits `decoderConfig.description` from that atom on the first output and whenever the
    format description object changes. Encoder drops (status 0, `FrameDropped`, NULL sample) are not errors and
    produce no chunk; the ABI's `encodeQueueSize` must still be decremented.
15. **NEW: the encoder silently changes what it was asked for.** Odd sizes are rounded down (1281x721 to 1280x720),
    mismatched frame sizes are scaled, non-native pixel formats are converted, non-increasing timestamps are
    accepted. The host must validate dimensions and timestamp order itself, convert guest pixels explicitly into a
    buffer from `VTCompressionSessionGetPixelBufferPool`, and read the coded size back from the first output.
16. **NEW: HDR encode needs consistent tags.** A session told the stream is BT.2020 HLG fails every frame with
    -12902 if the source buffers lack the same colour attachments (section 2.2). The host attaches the frame's
    colour tags to the IOSurface it encodes from, always.
17. **CONFIRMS implication 18 with a direct call**: `VTCompressionSessionCreate` returns -12908 for `'av01'` and
    `'vp09'`. Encoder scope on Apple is H.264 and HEVC.
18. **NEW: the frame processors stay out of the portable API** (section 1.3). If an embedder wants "enhance", it is
    a host feature flag over the two low-latency processors only, started off the decode path, never triggered by
    guest input alone. The section 0 disclosure (a model appearing after the class was merely touched) [UNSUPPORTED, see Verification] is the reason
    the classes should not even be loaded without that flag.
19. **NEW: three calls the host must not make**: `VTRegisterProfessionalVideoWorkflowVideoDecoders` (the header says
    not for network-facing applications), `kCMSampleBufferAttachmentKey_TrimDurationAtStart` or an explicit output
    PTS on video samples (they change the callback's timestamps), and `kVTDecodeFrame_EnableTemporalProcessing`
    (item 1).
20. **CONFIRMS `apple.md` 2.1 and 2.5 by running them**: `CanAcceptFormatDescription` gates reconfiguration (false
    for a new size or codec; ignoring it gives -12916 synchronously with no callback, so the chunk can be
    resubmitted to a new session without loss); a non-native destination format inserts a conversion.
21. **CORRECTS two entries of `apple.md` 2.2's "session properties worth setting".** `ThreadCount` is rejected by
    every hardware decoder here (-12900; only the software decoders list it), and `ReducedResolutionDecode` is
    supported by no decoder tried. Neither should appear in the ABI.

## Still open

1. **VP9 and AV1 were not decoded in this pass.** Only format-description and session creation ran. Whether an
   `av1C` without a sequence header decodes, whether a synthesised `vpcC` decodes, how superframes and
   `show_existing_frame` come out, and what the callback order is for those codecs are untested here.
2. **Lifetime result is for H.264 only.** The "no reference after `DecodeFrame` returns" finding was not repeated
   for HEVC, VP9 or AV1, nor on another OS version or an Intel Mac. It is not a documented contract.
3. **Which samples make a decoder care about `NotSync` / `DependsOnOthers`** was not isolated; the probe always set
   them correctly.
4. **Why the super-resolution model appeared** (section 0). Not established which call triggers the download, nor
   whether it happens for a sandboxed process.
5. **Gamut and transfer conversion through `VTPixelTransferSession`** (BT.2020 PQ or HLG to SDR BGRA, P3
   destinations): one YCbCr to YCbCr primaries case changed nothing; HDR to SDR `copyTo` is untested.
6. **Mid-stream encoder property changes**: `ProfileLevel` and `AllowFrameReordering` were accepted after frames had
   been encoded; whether they take effect, and whether a new format description is emitted, was not examined.
7. **Session-loss codes on a live session** (-12903, -12911, -17690, -17691, -17695) could not be provoked without
   sleep or a GPU switch, which the probe rules exclude. Their classes in section 4 remain [I].
8. **The `-8969` stickiness of the software H.264 decoder** was seen in five cases in one process; whether more good
   frames or an IDR with in-band parameter sets would revive the session was not tried.
9. **`VTSessionSetProperties` and the multi-image (MV-HEVC) functions** were read but not run.
10. **`kVTDecodeInfo_FrameInterrupted` and `SkippedLeadingFrameDropped`** were never observed; what provokes them is
    unknown.
11. **The rotation-session crash** was seen on build 26A428 only; whether other builds have it is unknown.

## Verification (independent pass)

Done 2026-11-11 on the same machine (macOS 27.0 build 26A428, Apple M5 Max) by a second reviewer whose brief was to
refute. Everything tagged [V-run] below holds for this OS and chip only. Other research probes were running at the
same time, so my millisecond figures are as soft as the report's.

**What I did.** Rebuilt all seven probe programs from the sources in `probes/surface/` (and re-ran `gen_keys.py`) into
`$SCRATCH/vt/verify-surface/`
with the flags in `run_all.sh`, ran each once (logs in `verify-surface/out/`), read every probe source, opened about
80 cited header locations, and wrote four small probes of my own for the points where the original probes did not
measure what the text claims. My probe sources and logs are in `verify-surface/mine/` (`vprobe.m`, `vprobe2.m`,
`vprobe3.m`, `vprobe4.m`, `matrix.py`; scratch only, nothing added to the repository). Build and run, for each:

```
P=docs/research/wasmer-media-2026-11-11/videotoolbox/probes/surface
M=$SCRATCH/vt/verify-surface/mine
clang -fobjc-arc -O1 -Wall -Wno-unused-parameter -Wno-unused-function -I$P $M/vprobe.m -o $M/vprobe \
  -framework Foundation -framework VideoToolbox -framework CoreMedia -framework CoreVideo -framework CoreFoundation -framework CoreGraphics
(cd $M && ./vprobe > vprobe.log)      # 2.8 s; vprobe2 1 s, vprobe3 and vprobe4 under 1 s, same flags
```

One build note: `run_all.sh` only works under `sh` (it relies on word splitting of `$FW`); pasting its `build` line into
zsh fails with `clang: error: unknown argument: '-framework Foundation ...'`. The report's command (`sh $P/run_all.sh $S`)
is correct as written.

`p4_frameproc` was run in its default mode only (`VT_PROBE_TOUCH_SUPERRES` unset). I did not instantiate the
super-resolution configuration, so the `VTSuperResolutionScaler` row of section 1.3 (6243 ms, 2546 ms, 53 ms) is **not
re-run**; those three numbers do appear in the first researcher's preserved log `surface/out/p4_frameproc_run2.log`.

### V.1 What reproduced

| Probe | Result of the re-run |
|---|---|
| `gen_keys.py` | `constants: 328 on macOS with a key group: 145`. Same as the report |
| `p1_props` | exit 0, 1.05 s. All 16 property listings regenerated. I parsed the report's tables 3.1 and 3.2 and compared them with my own run and with the header table: **114 rows, 0 mismatches** in cited line, availability and the per-session "Listed here" letters (`matrix.py`). Key counts (33 to 45 decoders, 71 to 169 encoders), encoder IDs, hardware read-backs, presets, `ThreadCount` = 3, `MaxFrameDelayCount` = 3, AV1 software create -12906, 4-byte `av1C` create 0 all match. One count does not: section 2.3 says "12 to 74 of the keys have no public constant"; the first researcher's own log and mine both give 12 to 99 (hardware HEVC encoder: 99) |
| `p1b_rotation_props_crash` | `create 0 0x100c16b30`, exit 134. `lldb -b -o run -k bt` shows `__stack_chk_fail + 96` under `VideoToolbox VTPixelRotationSessionCopySupportedPropertyDictionary + 796` under `main`. Exactly as reported |
| `p1c_hdr_encode_tags` | variant 0 `firstErr 0 n 4`, variant 1 `firstErr -12902 n 0`, variant 2 `firstErr 0 n 4`, variant 3 `firstErr 0 n 4`. As reported |
| `p2_decode_api` | exit 0, 1.5 s. Every non-timing line matches: decode order `0K 4 2 1d 3d 8 ...`, `output in PTS order=no, in decode order=YES` in all ten combinations, `cb-on-caller-thread=0/30` everywhere, `info.Async=0`, all FreeBlock counts, all section D to G codes (-12909, -8969, -666, -12903, -12916, -12902, -12900, -12901, -12780, -12906), the 3-sample buffer, the attachment table. Timing-dependent counts differ as the report warns (in-flight maximum 2 or 3 here against 4 and 3; outputs before Finish 27 or 28 against 26 and 27) |
| `p3_transfer` | exit 0, 1.1 s. Statuses, the -6680 for `RGBA`, the four colour-matrix lines, the 438 black rows, the ignored `ScalingMode` change, the destination-matrix line (393790 of 444342) and the rotation markers are identical. Steady-state times are between equal to and 1.6 times the report's; first-call times are not (V.3 item 3) |
| `p4_frameproc` | exit 0, 2.5 s. `isSupported=1` for all seven, limits, formats, the nil temporal-filter configuration and the `80x45 '2C0h'` motion buffer match. Session starts 42, 34, 472, 309, 321 ms (warm). Per-frame times are 1.15 to 2 times the report's (2.5, 6.8, 26.8, 15.9, 16.3 ms) |
| `p5_encode_api` | exit 0, 6.4 s. Encoder IDs, emit orders, pending counts, the dropped frame 1 on the low-latency encoder (`1[status 0 flags 0x2]`), the software `CompleteFrames(until frame 12)` emitting all 24, sample shapes (same bytes), the odd-input results, -12903 / -12902 misuse codes, -10279 and -12902 at 16384x8640, multi-pass lines (pass 1 was 126049 bytes against 126045) all match |

Do the probes measure what the text says? Checked and sound: the presentation-order test compares callback
timestamps with `CMTimeCompare`; the streams really contain reordered frames (PTS goes backwards in decode order,
checked in code and printed); "hardware" is read back from `UsingHardwareAcceleratedVideoDecoder` /
`...Encoder` or `EncoderID` in `p1_props`, and where the property is unreadable the report says so; the block-buffer
lifetime test orders `FreeBlock` against the caller's own release with a shared counter and poisons the block, and the
pixel check is an exact hash of one luma sample in sixteen against a copied-input baseline (a decoder reading poisoned
bytes would not pass it); the colour-matrix check separates BT.709 from BT.601 by 13 code values in green with an
observed error of 1.

Probe weaknesses that matter, each followed up in V.2 or V.3: (a) `wrote-pixels=yes` only means "some sampled byte is
non-zero"; (b) `cb-before-DecodeFrame-returned` counts *any* callback arriving during a call, not that frame's own;
(c) `pending()` is sampled 15 ms after each submission; (d) transfer costs are wall-clock only; (e) "software" for a
decoder is inferred from the specification key, since the property read fails on software sessions.

**Headers.** About 80 cited locations opened, including all that the Implications rely on. All say what the report
says. Function line numbers in sections 1, 2.1, 2.2 and 2.3 are exact for every function listed (checked by `grep -n`).
The counts hold: 34 headers, 78 exported functions, 328 constants, 45 error names of which 5 carry a comment, 30
decompression and 84 compression property keys, 55 `kVTProfileLevel_*` names, 14 frame-processor error codes. The
`grep` claims hold: no `CMTimebase`, `CMClock`, `CMBufferQueue`, `CVMetalTextureCache` in any VideoToolbox header;
nothing matching "annex b" or "start code" in VideoToolbox or CoreMedia headers; no decoder-list function; no
`ColorInfoGuessedBy` constant; `AdaptiveQP` only at `VTCompressionProperties.h:1588`. One citation is off by a line
(`VTDecompressionSession.h:75-77` is `76-78`). No header claim was found to be wrong.

### V.2 Results of my own probes

[V-run], verbatim lines from `verify-surface/mine/*.log`; `...` marks text cut from a line.

1. **Block-buffer lifetime holds for HEVC too** (closes part of "Still open" 2):
   ```
   hevc hw async                outputs=30 images=30 errs=0 | FreeBlock by our release=30, held past return=0, never=0 | freed before own callback=30/30
   hevc sw async                outputs=30 images=30 errs=0 | FreeBlock by our release=30, held past return=0, never=0 | freed before own callback=30/30
   ```
2. **Missing references are codec-specific, and for H.264 often silent:**
   ```
   h264 hw: IDR, then B with P missing          [dec#0(disp 0): call=0 cb=0 ... img=yes] [dec#2(disp 2): call=0 cb=0 flags=0x0 img=yes] [dec#3(disp 1): call=0 cb=0 flags=0x0 img=yes]
   h264 hw: IDR, then P whose ref P missing     [dec#0(disp 0): call=0 cb=0 ... img=yes] [dec#5(disp 8): call=0 cb=0 flags=0x0 img=yes] ...
   h264 hw: P first (the report's case)         [dec#1(disp 4): call=0 cb=-12909 flags=0x0 img=NULL]
   hevc hw: IDR, then B with P missing          [dec#0(disp 0): call=0 cb=0 ... img=yes] [dec#2(disp 2): call=0 cb=-12909 flags=0x0 img=NULL] ...
   hevc hw: P first                             [dec#1(disp 4): call=0 cb=-17694 flags=0xa img=NULL]
   hevc sw: P first                             [dec#1(disp 4): call=0 cb=0 flags=0x0 img=yes]
   ```
   Flags `0xa` are `kVTDecodeInfo_FrameDropped | kVTDecodeInfo_SkippedLeadingFrameDropped`.
3. **`MaxFrameDelayCount` is read-only on both hardware encoders** (the report ran the set on H.264 only):
   `hevc hw: supported-dict entry rw=ReadOnly; set 0 -> -12900; set 1 -> -12900; set 3 -> -12900; set -1 -> -12900; then AllowFrameReordering=false -> 0, MaxFrameDelayCount now reads 0 (status 0)`; the H.264 line is identical.
4. **A 640x360 frame in a 1280x720 session really is scaled** (the report inferred it from the output dimensions):
   `decoded 1280x720; luma at (608,328)=40 [bright here = copied unscaled], at (1216,656)=235 [bright here = scaled 2x]`.
5. **Transfers into caller memory are pixel-correct**, not merely non-zero:
   `mismatching samples: NV12 copy Y 0 C 0 of 2073600/518400; I420 Y 0 U 0 V 0; P010 (|out - (in<<8)| > 255) Y 0 C 0, max luma deviation 0`.
6. **`PixelBufferPoolIsShared` against the attributes a zero-copy host would pass:**
   ```
   NULL                                                 shared before decode=true after=true output='420v' IOSurface=1 status=0
   {PixelFormat 420v}                                   shared before decode=true after=true output='420v' IOSurface=1 status=0
   {IOSurfaceProperties {}, MetalCompatibility}         shared before decode=true after=true output='&8v0' IOSurface=1 status=0
   {420v, IOSurfaceProperties {}, MetalCompatibility}   shared before decode=true after=true output='420v' IOSurface=1 status=0
   {420f}                                               shared before decode=false after=false output='420f' IOSurface=1 status=0
   {[420v,420f]}                                        shared before decode=true after=true output='420v' IOSurface=1 status=0
   ```
   Asking for Metal compatibility **without** naming a pixel format makes the hardware H.264 decoder hand out `'&8v0'`,
   a compressed format, with the pool still "shared".
7. **Untagged NV12 to BGRA uses BT.709 at every size tried, on a fresh session each time** (the report used one
   pixel and a session that had already converted tagged sources):
   `untagged  320x240  status=0  mean |G - predicted| over 63 pixels: BT.709 0.81, BT.601 6.22`; 640x480, 720x576 and
   1920x1080 give 0.96 / 6.62, 0.99 / 6.83, 1.01 / 6.99.
8. **Odd encoder sizes are rounded down to even, both codecs:** `1283x723` gives `1282x722`, `1279x719` gives
   `1278x718`, `1286x726` stays, `1921x1081` gives `1920x1080`.
9. **8192x4320 H.264 is the software encoder, read back:**
   `8192x4320 H.264: create 0, EncoderID=com.apple.videotoolbox.videoencoder.h264`, and
   `8192x4320 H.264 + RequireHardware: create -12903` (run once). So `kVTInvalidSessionErr` is also a *create-time*
   "no hardware for this size" answer; section 4 classes it as "lost".
10. **The low-latency encoder satisfies `RequireHardware`:**
    `1280x720 H.264 low-latency + RequireHardware: create 0, EncoderID=com.apple.videotoolbox.videoencoder.h264.rtvc`
    (HEVC likewise). The encoder list also has `com.apple.videotoolbox.videoencoder.h264.rtvc.sw`, which the report's
    excerpt omits.
11. **The header's own low-latency recipe fails here:**
    `h264 low-latency: create 0; PrioritizeEncodingSpeedOverQuality listed=0 set(true)=-12900 read=-12900` (HEVC likewise).
12. **The `avcC` atom is a complete record:** `numSPS 1 (len 11, equals parameter set 0: yes); numPPS 1 (len 4, equals parameter set 1: yes); trailing bytes 4`.
13. **A session created from a bare `'avc1'` description fails on first decode with a code the report does not list:**
    `bare 'avc1' session: create 0, UsingHardware=?; decode key frame: call 0, callback -8971 image=NULL`.
14. **Asynchronous `DecodeFrame` does block** (3840x2160 H.264, 24 frames):
    ```
    sync  submit loop 66.7 ms (sum of DecodeFrame calls 66.6 ms, longest call 10.5 ms), all outputs after 66.8 ms; ... calls whose OWN callback arrived before return=24/24; max submitted-minus-delivered=0; max NumberOfFramesBeingDecoded=0
    async submit loop 41.6 ms (sum of DecodeFrame calls 41.5 ms, longest call 6.5 ms), all outputs after 47.3 ms; calls during which ANY callback arrived=20/24, calls whose OWN callback arrived before return=0/24; max submitted-minus-delivered=4; max NumberOfFramesBeingDecoded=4
    ```
    The submitting thread spent 41.5 of 47.3 ms inside `DecodeFrame`, and never had more than 4 frames outstanding.
15. **`Invalidate` delivers the frames in flight; it does not drop them:**
    `run 0: accepted 24; callbacks before Invalidate 20, when Invalidate returned 24, 300 ms later 24 (with image 24, with error status 0)` (three runs, identical).
16. **No software route for VP9 either:** after registering both codecs, `vp09 EnableHardware=false` gives `create -12906`
    and `av01 EnableHardware=false` gives `create -12906`; `vp09 default (not registered)` gives `create -12906`.
17. **Pixel transfer is not "one core":**
    ```
    NV12 -> BGRA caller        wall 0.257 ms/frame, process CPU 0.583 ms/frame, CPU/wall = 2.27
    P010 -> BGRA caller        wall 0.219 ms/frame, process CPU 0.752 ms/frame, CPU/wall = 3.43
    NV12 -> I420 caller        wall 0.149 ms/frame, process CPU 0.144 ms/frame, CPU/wall = 0.97
    NV12 -> BGRA IOSurface     wall 0.727 ms/frame, process CPU 0.205 ms/frame, CPU/wall = 0.28
    ```

### V.3 Refuted or unsupported claims, with corrections

Each item below carries a marker in the text above.

1. **Section 0, "Quoted probe output is verbatim from the logs". UNSUPPORTED.** Of 128 quoted output lines, 43 do
   not occur in any preserved log (`surface/out`, `surface/rerun/out`, `surface/rerun2/out`). Five are acknowledged
   condensations; the other 38 are all lines carrying a millisecond figure or a timing-dependent count, evidently from
   runs whose logs were overwritten. Their non-timing content agrees with the preserved logs and with my run.
   Correction: treat every quoted millisecond value and every "N/30" count as an example from an unpreserved run. The
   `p4_frameproc` "first run" block and all status codes, key lists and byte dumps are traceable.
2. **Section 1.1, "Conversion of a 1080p frame costs 0.14 to 0.75 ms on one core". REFUTED** for the "one core" part
   (V.2 item 17). The figures are wall-clock. YCbCr to BGRA into caller memory uses 2.3 to 3.4 times as much CPU time
   as wall time (0.58 to 0.75 CPU-ms per 1080p frame); planar-to-planar conversions are single-threaded; into an
   IOSurface most of the wall time is not process CPU time at all. Correction: budget 0.6 to 0.8 CPU-ms per 1080p
   BGRA `copyTo`, spread over several threads the host does not control.
3. **Section 1.1, "The first call for a new format pair can cost 35 to 75 ms". UNSUPPORTED.** The quoted 74.58 and
   34.88 ms are in no preserved log. Preserved and new runs give, for `ARGB` and `RGhA`: 53.7 / 13.6, 7.1 / 1.2,
   12.0 / 5.8, 12.0 / 2.3, 12.1 / 1.3 ms. Correction: a first-use cost exists and is typically about 10 ms for `ARGB`
   and 1 to 14 ms for `RGhA`, with one outlier above 50 ms on a loaded machine.
4. **Section 1.3 and Implication 18, the model "appeared after the class was merely touched". UNSUPPORTED as stated.**
   Section 0 correctly tags the cause [I]; these two places state it as fact. What is established: the status read
   `DownloadRequired` at 12:39 and `Ready` eight minutes later, and no other source in the probes tree or the scratch
   area names the class (I repeated the `grep`). Which call triggered it, and whether an unrelated system process did,
   is not established. The design conclusion (keep the classes behind a flag) does not depend on the cause.
5. **Section 1.4, "36 encoders ... only H.264, HEVC (and wrappers), ProRes, JPEG and H.263". REFUTED** in the word
   "only". The list of 36 also holds two raw encoders (`...videoencoder.24rgb`, `...32argb`) and three with codec
   types `'ftvc'` and `'ftvh'` (`ftvc.ave`, `ftvc.sw`, `ftvh.ave`), plus a fourth H.264 entry, `h264.rtvc.sw`.
6. **Section 2.1, "Any requested output format is honoured, and each one flips `PixelBufferPoolIsShared` to false".
   REFUTED** (V.2 item 6). Requesting the decoder's own format, or a list that contains it, leaves the pool shared.
   Only formats the decoder does not produce flip it. Correction for the design: pass an explicit `'420v'` (or
   `'x420'` for 10-bit) together with the IOSurface and Metal keys; with the Metal key and no format the output is
   `'&8v0'`, which a CPU `copyTo` or a plain plane import would have to handle. The report's `'x420'` and `'420f'`
   cases were run against an 8-bit video-range stream only.
7. **Section 2.2, "8192x4320 H.264 ... takes 369 ms per frame". UNSUPPORTED.** The probe encodes exactly one frame in
   a fresh session and times `EncodeFrame` + `CompleteFrames`, so the figure includes session start (352, 389, 314,
   476 ms across runs). No steady-state rate was measured. The underlying claim that this is not the hardware
   encoder is now confirmed by `EncoderID` (V.2 item 9).
8. **Section 3.2, `PrioritizeEncodingSpeedOverQuality`: "set true for realtime (header recommendation, lines
   61-65)". UNSUPPORTED.** Lines 61-65 are the recipe for "Ultra-low-latency conferencing and cloud gaming" and pair
   this key with `EnableLowLatencyRateControl`. The header's recipe for "Live capture and live broadcast" (lines
   49-51) is only `RealTime` + `ExpectedFrameRate`. And on this machine the low-latency encoders reject the key with
   -12900 (V.2 item 11), so the cited recipe cannot be applied as written.
9. **Section 6, "Key-frame discipline: a delta frame first is just 'bad data'", and Implication 7(c), "the host
   cannot tell 'corrupt' from 'needs a key frame' by code". REFUTED as general statements** (V.2 item 2). They hold
   for H.264 only. Hardware HEVC answers a delta frame first with `kVTVideoDecoderReferenceMissingErr` (-17694) and
   flags `FrameDropped | SkippedLeadingFrameDropped`, which is exactly a "needs a key frame" signal. Software HEVC
   returns status 0 **with an image** for the same input. Both H.264 decoders return status 0 with an image for a B or
   P frame whose reference was never submitted after an IDR. Corrections: (i) map -17694 and the
   `SkippedLeadingFrameDropped` bit to "drop, waiting for key frame", not to "corrupt"; (ii) the stronger reason for
   the host to enforce key-frame-first, and to drop until a key frame after any gap, is that VideoToolbox can return
   a successful, wrong picture; (iii) "Still open" 10 is half answered: `SkippedLeadingFrameDropped` is provoked by
   a leading delta frame on the hardware HEVC decoder.
10. **Implication 5, "CORRECTS `apple.md` 2.1". UNSUPPORTED as a correction.** One observation on macOS 27 / M5 Max
    (a 4-byte `av1C` creates a hardware session) does not show that the community report is wrong for the OS versions
    and chips it came from, and no AV1 frame was decoded. Read it as "did not reproduce here". The bare `'avc1'`
    case (V.2 item 13) shows how little a successful create means.
11. **Implication 6, "PARTLY ANSWERS `apple.md` open question 1". UNSUPPORTED.** The open question is about Macs
    *without* AV1 hardware. This machine has it. What was shown is narrower: with hardware present, asking for
    software AV1 (and, V.2 item 16, software VP9) fails with -12906. What a hardware-less Mac does with the default
    specification is still untested.

Smaller inaccuracies, not marked in the text:

- Section 2.3, "12 to 74 of the keys have no public constant": the range is 12 to 99 in every log (74 is the
  hardware H.264 encoder, 99 the hardware HEVC encoder).
- Section 3.2 presets: the quoted `VideoConferencing ... EnableLTR=1` line is the H.264 low-latency session. The HEVC
  low-latency session prints `EnableLTR=0`.
- Section 6, back-pressure row: the cited evidence ("20 to 27 of 30 async calls saw a callback arrive before they
  returned") does not show blocking, because the probe counts any callback, including earlier frames'. The claim
  itself is right; V.2 item 14 is the evidence.
- Section 2.2 / Implication 12, "zero pending frames": `NumberOfPendingFrames` was sampled 15 ms after each
  submission, so it shows "nothing held waiting for a later frame", not "nothing in the encoder at any instant".
- Section 2.3, "usable key presence test": true for the encoder and decoder keys I tried (`listed=0` went with
  -12900, `listed=1` with 0), but the pixel-transfer session accepts `RealTime` (`set RealTime=true -> 0`) although
  its dictionary does not list it, and decoders list keys they refuse to read. Presence is a hint in both directions.
- Section 5.1, `TrimDurationAtStart` "is an audio priming tool": the header says only "to prime the decoder". [I].
- Section 5.2, "In every mode (hardware and software, synchronous, asynchronous, asynchronous + temporal)": the
  FreeBlock runs were hardware sync / async / async+temporal and software sync / async. Software async+temporal was
  not run.
- Section 1.2, "the rotated image is stretched into it" and "also converts format (to BGRA)": status 0 and one marker
  position were checked; the BGRA pixels were not examined.
- Section 3.1 / Implication 21, "`ThreadCount` is rejected by every hardware decoder": the *set* was run on hardware
  H.264 only; for the other hardware sessions the evidence is absence from the dictionary and a failed read.

### V.4 The Implications, graded

**Solid** (evidence reproduced, conclusion follows): 1 (reorder in the host), 2 (foreign-thread callback; the cap of
4 is now backed by V.2 item 14), 3 (one callback per accepted frame, which also held across `Invalidate`, V.2 item
15), 8 (block-buffer lifetime, now for HEVC too; still behaviour, not contract), 9, 10 (now with pixel-exact checks
and fresh-session colour checks; add the CPU correction of V.3 item 2 and the `'&8v0'` caveat of item 6), 11 (crash
reproduced with backtrace), 14 (record verified complete), 15 (scaling and even-rounding verified), 16 (HEVC
hardware, HLG, 1280x720 only), 17, 19, 20, 21.

**Solid in the observation, overreaching in the conclusion:**

- **4.** Late failure is real and worse than stated (V.2 items 9 and 13 add -12903 at create and -8971 at first
  decode). "Unsupported rather than corrupt" on the first frame is a design choice the evidence permits but does not
  force.
- **7.** (a) and (b) hold for H.264. (c) is refuted (V.3 item 9). The five classes should be keyed by codec and
  decoder kind, not by code alone.
- **12.** The facts hold and extend to HEVC. The recommendation to keep `latencyMode: "realtime"` on the normal
  encoder is a judgement that goes against the header's recipe for conferencing; "no hardware property" is weaker
  than it sounds, since the `rtvc` encoders satisfy `RequireHardware` (V.2 item 10); and
  `PrioritizeEncodingSpeedOverQuality` belongs to the normal encoders only (V.2 item 11), which the mapping should
  say explicitly.
- **13.** "Must create a low-latency session" is too strong for HEVC, where the hardware encoder lists
  `BaseLayerFrameRate` (table 3.2); whether that yields a usable `L1T2` was not tested.
- **18.** The verdict stands. Its stated reason is [I] (V.3 item 4).
- **5, 6.** See V.3 items 10 and 11.

**A designer must not rely on:** any single millisecond figure in this report; the "one core" cost; `-12909` meaning
the same thing across codecs; a status-0 callback meaning a correct picture; `PixelBufferPoolIsShared = true`
meaning an uncompressed `'420v'` buffer; session creation or `PrepareToEncodeFrames` meaning the configuration works;
anything about VP9 or AV1 decode beyond "a session object can be created".
