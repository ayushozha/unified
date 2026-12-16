# VTDecompressionSession: experiments on this machine

Research date: 2026-11-11. Second pass over the decode half of
`docs/research/wasmer-media-2026-11-11/apple.md` (called "apple.md"
below). That pass was done from headers and other engines' source. This one ran code.

## 0. Method, tags, environment

**Tags.**
- **[V-run]** observed in a probe on this machine. Holds for **macOS 27.0 (26A428), Apple M5 Max** only.
- **[V-hdr]** read in an SDK header, cited `file:line`. `SDK:` = `/Library/Developer/CommandLineTools/SDKs/MacOSX27.0.sdk/System/Library/Frameworks/`.
- **[I]** inferred or from memory. Not checked.

**Probes.** Objective-C, one file per question, in
`docs/research/wasmer-media-2026-11-11/videotoolbox/probes/decode/`:

| File | Question |
|---|---|
| `vtp.h`, `vtp_proc.h` | shared helpers: our `.vts` stream file, format descriptions, sample buffers, helper-process CPU |
| `mkstream.m` | makes test streams with `VTCompressionSession` (no ffmpeg here) |
| `p01_order.m` | output order, threads, serialization, drain |
| `p02_fmtdesc.m` | the two format-description paths; wrong dimensions; broken config records |
| `p03_pixbuf.m` | output pixel buffers, colour attachments, pool behaviour |
| `p04_flags.m` | `DoNotOutputFrame`, `1xRealTimePlayback`, key frame + drain, `Invalidate` |
| `p05_midstream.m` | format changes mid-stream, cost of replacing a session |
| `p06_badinput.m` | malformed input, exact `OSStatus` |
| `p07_hwsel.m` | hardware selection, capability, supported properties |
| `p08_limits.m` | concurrent sessions, maximum and minimum dimensions (includes a hand-written H.264 writer) |
| `p09_throughput.m` | frames per second and CPU, with and without a CPU copy |
| `p10_vp9_av1.m` | VP9 and AV1 with official vectors (own IVF and WebM parsers) |
| `p11_oop.m` | where decoding runs |
| `p12_helper_loss.m` | what happens when the decoder helper process dies |
| `build.sh`, `run_all.sh` | exact build and run commands |

**Build command** (one per probe; `build.sh` loops over them):

```
/usr/bin/clang -O2 -fobjc-arc -Wall -Wno-unused-function -Wno-four-char-constants -Wno-multichar -Wno-deprecated-declarations \
  -I<probes>/decode <probes>/decode/<name>.m -o <scratch>/bin/<name> \
  -framework Foundation -framework VideoToolbox -framework CoreMedia -framework CoreVideo -framework IOSurface -framework CoreFoundation
```

**Run commands.** Every command is in `run_all.sh`, in the order of this report. `<scratch>` is
`$SCRATCH/vt`;
binaries are in `<scratch>/bin`, streams in `<scratch>/streams`, vectors in `<scratch>/vectors`, outputs in
`<scratch>/out_*.txt`. In the sections below, `B` = `<scratch>/bin`, `T` = `<scratch>/streams`.
Output lines are quoted verbatim; `[…]` marks where a long line was cut.

**Test streams** (all from the hardware encoder, `hwEncoder=yes` in every `mkstream` line):

| File | What | Decode order of the first samples (pts) |
|---|---|---|
| `h264_1080_b.vts` | H.264 High 1920x1080, 60 fps, 120 samples, 11.7 Mbit/s, B-frames, BT.709 VUI | `0K 4 2 1d 3d 8 6 5d 7d 12 10 9d` |
| `hevc_1080_b.vts` | HEVC Main, same shape, 7.3 Mbit/s | same |
| `h264_2160_b.vts`, `hevc_2160_b.vts` | 3840x2160, 60 fps, 47.0 / 29.5 Mbit/s, B-frames | same |
| `h264_360_b.vts`, `hevc_360_b.vts` | 640x360, B-frames, BT.709 VUI | same |
| `h264_1080_main_nocolor.vts`, `hevc_1080_nocolor.vts` | 1080p, no reordering, no colour description in the SPS | `0K 1d 2 3d …` |
| `hevc_1080_main10_pq.vts` | HEVC Main10, BT.2020 + PQ | B-frames |
| `h264_1080_fullrange.vts`, `hevc_1080_fullrange.vts` | encoded from `'420f'` frames (full range) | B-frames |
| `h264_720_baseline.vts` | H.264 Baseline 1280x720 | no reordering |
| `avc1_4096sq`, `hvc1_4096sq`, `hvc1_8192sq`, `hvc1_8192x4320`, `hvc1_16384x2160`, `hvc1_16384x8192`, `hvc1_64x64`, `hvc1_48x48`, `hvc1_16x16` | size tests, 4 samples each | |

`mkstream` confirms the reordering from the sample timing: `pts-decreasing steps=58, max frames held for reorder=2`
(H.264) and `steps=60, … =2` (HEVC). The encoder refused H.264 8192x8192 and both codecs at 16384x16384
(`callback=-10279`, `-12902`), so larger H.264 sizes use a hand-written stream (section 8). [V-run]

**Caveats.**
- Other programs were using VideoToolbox on this machine during the measurements. `p11_oop` saw another client's
  `VTEncoderXPCService` at 255–667% CPU, and `uptime` showed load averages between 5 and 15. Timings were stable
  across repeats to roughly ±20% [REFUTED, see Verification]; CPU percentages below a few percent of a core moved by ±2 points between
  runs. Treat small differences as noise. [V-run]
- "Hardware" below means `kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder` read back true.
  "Software" means the session was created with `EnableHardwareAcceleratedVideoDecoder = false`.

## 1. Output order, threads, drain

Run: `B/p01_order T/h264_1080_b.vts 32 1`, the same for `hevc_1080_b.vts`, then with a 20 ms callback
(`… 32 20`), with no idle before the drain (`… 32 1 0`), and with the software decoder (`… 32 1 300 sw`).

### 1.1 No flag combination gives presentation order

The same line appeared for all four flag values (0, async = 0x1, temporal = 0x8, both = 0x9), for H.264 and
HEVC, hardware and software — 16 combinations: [V-run]

```
  decode order pts:   0 4 2 1 3 8 6 5 7 12 10 9 11 16 14 13 15 20 18 17 19 24 22 21 23 28 26 25 27 32 30 29
  callback order pts: 0 4 2 1 3 8 6 5 7 12 10 9 11 16 14 13 15 20 18 17 19 24 22 21 23 28 26 25 27 32 30 29
  presentation order: NO; equals decode order: YES; reorder depth a host needs for this output: 2
```

- Output is always in **decode order**. `kVTDecodeFrame_EnableTemporalProcessing` changed nothing observable:
  not the order, not the timing, not what the drain calls do. [V-run]
- The header only says the callback "will not necessarily be called in display order" and that the temporal
  flag makes it "legal for the decoder to delay frames". It never promises display order. [V-hdr]
  `SDK:VideoToolbox.framework/Headers/VTDecompressionSession.h:59`, `SDK:…/VTErrors.h:90-94`
- **Reorder buffer for these streams: 2 frames.** That is a property of what this encoder produced (a
  two-level B pyramid). The general bound comes from the stream (`max_num_reorder_frames` in the SPS VUI, else
  the DPB size, up to 16 frames). [I]
- VP9 and AV1 vectors came out in ascending pts (section 10). [V-run]

### 1.2 Which thread, and when

```
== avc1 sync flags=0x0 usingHW=yes main tid=694952 name=(unnamed) ==
  callbacks on the submitting thread: 0/32; delivered while the same frame's DecodeFrame call was still on the stack: 32/32; […] callback infoFlags Asynchronous: 0/32; max concurrent callbacks: 1 (callback sleeps 1 ms)
  callback threads: [tid=694958 name="com.apple.coremedia.sharedRootQueue.47" queue="vtdecoder-callback-queue-0x79f30e99a0" x32]
== avc1 async flags=0x1 usingHW=yes […]
  callbacks on the submitting thread: 0/32; delivered while the same frame's DecodeFrame call was still on the stack: 0/32; […] callback infoFlags Asynchronous: 32/32; max concurrent callbacks: 1 (callback sleeps 1 ms)
```

- The callback **never runs on the submitting thread**, not even in synchronous mode. [REFUTED, see Verification] It runs on a serial
  dispatch queue named `vtdecoder-callback-queue-0x…`, on a `com.apple.coremedia.sharedRootQueue` worker. In
  synchronous mode the caller is blocked inside `DecodeFrame` while that queue runs the callback. [V-run]
- Callbacks are **serialized**: at most one at a time in every run (1 ms, 20 ms and 0 ms callbacks). [V-run]
- Flags 0 and 0x8: every callback ran before its own `DecodeFrame` returned. Flags 0x1 and 0x9: none did, and
  the callback's `infoFlags` had `kVTDecodeInfo_Asynchronous`. [V-run]
- `infoFlagsOut` from `DecodeFrame` never had the Asynchronous bit, in any mode
  (`infoFlagsOut had Asynchronous on 0 calls`). Do not use it to detect asynchronous operation. [V-run]
- The **software H.264 decoder ignores the async flag**: with 0x1 it still delivered every frame inside the call
  (`delivered while the same frame's DecodeFrame call was still on the stack: 32/32`, `max
  NumberOfFramesBeingDecoded seen 0`). The software HEVC decoder is asynchronous, with up to 7 frames in flight.
  [V-run]

### 1.3 Back pressure

- Hardware sessions keep **at most 4 frames in flight** (`max NumberOfFramesBeingDecoded seen 4`). When 4 are
  outstanding, `VTDecompressionSessionDecodeFrame` blocks until a callback returns. [V-run]
- With a 20 ms callback, feeding 32 samples asynchronously took `651.1 ms` (`longest DecodeFrame call 42.57 ms`):
  the decode call absorbs the callback's delay. This is Apple's "blocking inside the output callback causes
  back pressure" (apple.md 2.2), now measured. [V-run]

### 1.4 What the drain calls change

```
== avc1 async flags=0x1 usingHW=yes […]
  callbacks: 30 ran before their DecodeFrame-loop iteration returned; 30 by end of feed; 30 after 0 ms idle; 30 after FinishDelayedFrames (returned 0 in 0.06 ms); 32 after WaitForAsynchronousFrames (returned 0 in 2.47 ms)
```

- `VTDecompressionSessionFinishDelayedFrames` returned at once and did not wait (30 of 32 delivered).
  `VTDecompressionSessionWaitForAsynchronousFrames` blocked until all 32 were delivered. This matches the
  header. [V-run] [V-hdr] `SDK:…/VTDecompressionSession.h:268-272, 292-297`
- Nothing is held back without a drain. With a 300 ms idle and no drain call, all 32 frames had arrived, for
  every flag value. The last frames of a stream do not need `FinishDelayedFrames` on these decoders. [V-run]

## 2. Format description paths

Run: `B/p02_fmtdesc T/h264_1080_b.vts T/hevc_1080_b.vts T/h264_1080_main_nocolor.vts`

```
== h264_1080_b.vts: avc1 1920x1080, config record avcC 36 bytes ==
  A: Create + SampleDescriptionExtensionAtoms    fmt dims 1920x1080; create 0; 12/12 frames ok, […] frame0 1920x1080 420v luma-hash 66ee83a2bfa02a70
  B: CreateFromH264ParameterSets (2 sets)        fmt dims 1920x1080; create 0; 12/12 frames ok, […] frame0 1920x1080 420v luma-hash 66ee83a2bfa02a70
  CMFormatDescriptionEqual(A, B) = 0
  A extensions: { SampleDescriptionExtensionAtoms = { avcC = {length = 36, […] }; }; }
  B extensions: { CVFieldCount = 1; CVImageBufferChromaLocationBottomField = Left; CVImageBufferChromaLocationTopField = Left; CVImageBufferColorPrimaries = "ITU_R_709_2"; CVImageBufferTransferFunction = "ITU_R_709_2"; CVImageBufferYCbCrMatrix = "ITU_R_709_2"; FullRangeVideo = 0; SampleDescriptionExtensionAtoms = { avcC = […] }; }
  A with width=0 height=0                        fmt dims 0x0; create 0; 0/12 frames ok, 12 callback errors (first -6661), […]
  A with wrong dims 320x240                      fmt dims 320x240; create 0; 12/12 frames ok, […] frame0 320x240 420v […]
                                                   output differs in size from the stream: mean |luma - reference| = 21.6 if the picture was SCALED, 0.0 if it was CROPPED/PADDED
  A with wrong dims 7680x4320                    fmt dims 7680x4320; create 0; 12/12 frames ok, […] frame0 7680x4320 420v […]
  no config record at all                        fmt dims 1920x1080; create 0; 0/12 frames ok, 12 callback errors (first -8971), […]
  config record truncated to half                fmt dims 1920x1080; create 0; 0/12 frames ok, 12 callback errors (first -12909), […]
  config record = 0xA5 bytes                     fmt dims 1920x1080; create 0; 0/12 frames ok, 12 callback errors (first -12910), […]
```

- **Both paths decode, bit-identically** (same luma hash), for H.264 and HEVC. The raw `avcC`/`hvcC` bytes can
  be passed through `CMVideoFormatDescriptionCreate` + `SampleDescriptionExtensionAtoms` without parsing. [V-run]
- The two descriptions are not equal. Path B (`CreateFrom…ParameterSets`) parses the SPS in this process and
  adds colour, range and chroma-location extensions from the VUI, and takes the dimensions from the SPS. Path A
  carries only what the caller put in. [V-run]
- **The dimensions given to `CMVideoFormatDescriptionCreate` decide the output buffer size.** Wrong dimensions
  do not fail: the picture is **cropped** to them (top-left 320x240 of the 1080p picture, difference 0.0) or
  **padded** up to them (7680x4320 buffer). [V-run] The header agrees [UNSUPPORTED, see Verification]: without
  `AllowBitstreamToChangeFrameDimensions`, "all decoded frames will have the same dimensions as specified in
  the format description … the output buffer will be padded". [V-hdr] `SDK:…/VTDecompressionProperties.h:380-396`
- Dimensions 0x0: H.264 fails every frame with `-6661` (not in `VTErrors.h`); HEVC decodes at the true size
  (`frame0 1920x1080`). [V-run]
- A missing or broken config record is not always caught at creation: [V-run]

| Config record | H.264 | HEVC |
|---|---|---|
| none | create 0; every frame `-8971` in the callback | create `-1000` |
| first half only | create 0; every frame `-12909` | create 0; every frame `-12909` |
| `0xA5` bytes | create 0; every frame `-12910` | create `-4` |

  `-12909` = `kVTVideoDecoderBadDataErr`, `-12910` = `kVTVideoDecoderUnsupportedDataFormatErr`. [V-hdr]
  `SDK:…/VTErrors.h:38-39`. `-8971`, `-6661`, `-1000`, `-4` are not in `VTErrors.h`; `-8971` is the legacy
  QuickTime `codecExtensionNotFoundErr`. [I]

## 3. Output pixel buffers

Run: `B/p03_pixbuf attrs <stream>`, `B/p03_pixbuf color <a> <b>`, `B/p03_pixbuf pool <stream>`.

### 3.1 What each request delivers (1920x1080)

All outputs were IOSurface-backed, including with `NULL` attributes. [V-run]

| `destinationImageBufferAttributes` | H.264 / HEVC 8-bit stream | HEVC Main10 stream | `PixelBufferPoolIsShared` (8-bit / 10-bit) |
|---|---|---|---|
| `NULL` | `'420v'` | **`'p420'`** | true / true |
| `IOSurfaceProperties = {}` | `'420v'` | **`'p420'`** | true / true |
| `MetalCompatibility = true` only | **`'&8v0'`** | **`'&xv0'`** | true / true |
| `'420v'` | `'420v'` | `'420v'` | true / **false** |
| `'420f'` | `'420f'` | `'420f'` | **false** / false |
| `['420v','420f']` + `IOSurfaceProperties` (what `native-media.rs` asks for) | `'420v'` | `'420v'` | true / **false** |
| `'x420'` | `'x420'` | `'x420'` | **false** / true |
| `'BGRA'` | `'BGRA'` | `'BGRA'` | false / false |
| `'y420'` (planar I420) | `'y420'`, 3 planes | `'y420'` | false / false |

- **With no pixel format requested, a 10-bit stream comes out as `'p420'`** (packed 10-bit, plane 0
  `bytesPerRow=2560` for 1920 pixels, `bytesPerElement=4`), not `'x420'`. With `MetalCompatibility` alone, or
  with PQ colour extensions on the description, it comes out **lossless-compressed**: `'&8v0'` / `'&xv0'`
  (plane 0 `bytesPerRow=61440`, `bytesPerElement=1024`). These are the formats `CVPixelBuffer.h` describes as
  "Lossless-compressed form of …". [V-run] [V-hdr] `SDK:CoreVideo.framework/Headers/CVPixelBuffer.h:155-157`
- `PixelBufferPoolIsShared = false` together with `kVTDecodeInfo_ImageBufferModifiable` (0x4) on the frame marks
  a conversion after the decoder (the frame is a copy the client owns). True and 0x0 means the decoder's own
  buffer. [V-run]; the pool property is documented at [V-hdr] `SDK:…/VTDecompressionProperties.h:56-67`
- `kVTDecompressionPropertyKey_SupportedPixelFormatsOrderedByQuality` / `…ByPerformance` return `-12900` on
  these sessions. The native format cannot be asked for; it has to be known. [V-run]

### 3.2 Geometry: the buffer is 1080 high, not 1088

```
    pixel format '420v' 1920x1080, planes=2, IOSurface-backed=yes (surface 1920x1080, allocSize=3136384, id=183)
    cleanRect=(0,0 1920x1080) displaySize=1920x1080 encodedSize=1920x1080 extendedPixels(l,r,t,b)=0,0,0,8 dataSize=3136384
    plane 0: 1920x1080 bytesPerRow=1920 (surface plane 1920x1080 bpr=1920 bytesPerElement=1)
    plane 1: 960x540 bytesPerRow=1920 (surface plane 960x540 bpr=1920 bytesPerElement=2)
```

- `CVPixelBufferGetHeight` is **1080**, the IOSurface is 1920x1080, the clean rect is the whole buffer. The 8
  macroblock-padding rows exist only as `ExtendedPixelsBottom = 8` (allocation 3136384 bytes ≈ 1920 x 1088 x 1.5).
  [V-run]
- Converted outputs (`'420f'`, `'x420'` from 8-bit, `'BGRA'`, `'y420'`) have `extendedPixels … 0`. [V-run]
- `bytesPerRow` was exactly the row size for 1920 and 3840 wide buffers (the pool attributes say
  `BytesPerRowAlignment = 64`, and both widths are multiples of 64). Other widths were not measured for stride.
  [V-run]
- 3840x2160: `'420v'`, planes 3840x2160 and 1920x1080, `bytesPerRow=3840`, no extended pixels. [V-run]

### 3.3 Colour attachments: from the format description, not from the bitstream

`B/p03_pixbuf color …` decodes one frame per case and prints the buffer's attachments.

```
== colour attachment provenance: h264_1080_b.vts ==
  atoms only, no colour extensions
      -> primaries=ITU_R_709_2 transfer=ITU_R_709_2 matrix=ITU_R_709_2 pixfmt='420v' chromaLoc=(absent) ColorInfoGuessedBy=VideoToolbox
  format description from parameter sets
      -> primaries=ITU_R_709_2 transfer=ITU_R_709_2 matrix=ITU_R_709_2 pixfmt='420v' chromaLoc=Left ColorInfoGuessedBy=(absent)
  atoms + extensions claiming BT.2020 / PQ
      -> primaries=ITU_R_2020 transfer=SMPTE_ST_2084_PQ matrix=ITU_R_2020 pixfmt='420v' chromaLoc=(absent) ColorInfoGuessedBy=(absent)
== colour attachment provenance: h264_360_b.vts ==
  atoms only, no colour extensions
      -> primaries=SMPTE_C transfer=ITU_R_709_2 matrix=ITU_R_601_4 pixfmt='420v' chromaLoc=(absent) ColorInfoGuessedBy=VideoToolbox
== colour attachment provenance: hevc_1080_main10_pq.vts ==
  atoms only, no colour extensions
      -> primaries=ITU_R_709_2 transfer=ITU_R_709_2 matrix=ITU_R_709_2 pixfmt='p420' chromaLoc=(absent) ColorInfoGuessedBy=VideoToolbox
  format description from parameter sets
      -> primaries=ITU_R_2020 transfer=SMPTE_ST_2084_PQ matrix=ITU_R_2020 pixfmt='&xv0' chromaLoc=Left ColorInfoGuessedBy=(absent)
```

- **The decoder does not copy the VUI colour description onto the frame.** Primaries, transfer and matrix come
  from the format description's extensions. If the description has none, VideoToolbox **guesses from the
  picture size** and marks the buffer `ColorInfoGuessedBy = VideoToolbox`. [V-run]
- The guess can contradict the bitstream: `h264_360_b` carries BT.709 in its VUI and got SMPTE-C / BT.601;
  the PQ BT.2020 stream got BT.709. [V-run]
- Extensions win over the VUI when they disagree (BT.709 VUI + BT.2020/PQ extensions → BT.2020/PQ). [V-run]
- **Range does come from the bitstream.** The full-range streams decoded to `'420f'` with atoms only, and a
  `FullRangeVideo = true` extension on a video-range stream left the output `'420v'`. [V-run]
- A `CGColorSpace` attachment is added alongside the three strings. No attachments in the "do not propagate"
  set. [V-run]
- Path B (`CreateFrom…ParameterSets`) carries the VUI over, so its frames get the right tags without the host
  parsing anything. When the VUI has no colour description it also falls back to the guess. [V-run]

### 3.4 Cost of asking for BGRA

`cost:` lines from `p03_pixbuf attrs` (best of 3 passes over 120 frames, asynchronous, as fast as possible):

| Request | H.264 1080p | HEVC 1080p | H.264 2160p |
|---|---|---|---|
| native (`NULL`, `'420v'`, list) | 0.518–0.521 ms/frame | 0.384–0.648 | 2.05–3.05 |
| `'420f'` (range conversion) | 0.691 | 0.559 | 3.62 |
| `'x420'` from 8-bit | 0.722 | 0.583 | 2.06 |
| `'BGRA'` | **0.886** | 0.734 | 2.75 |
| `'BGRA'` + IOSurface + Metal | 0.872 | 0.902 | 2.77 |

- At 1080p the BGRA request costs about **+0.2 to +0.4 ms per frame of pipeline time** (H.264: 0.52 → 0.89 ms,
  1919 → 1129 fps). CPU time in the calling process did not move (0.08–0.12 ms/frame in every row): the
  conversion runs outside this process. [V-run]
- The 2160p column is too noisy to rank (the same native request measured 2.05 and 3.05 ms). [V-run]
- A BGRA 1080p buffer is 8.3 MB against 3.1 MB for `'420v'`. [V-run]

### 3.5 The pool grows without limit if frames are held

```
  pool (avc1, 3840x2160): release every output: 240 frames ok, 0 errors […], distinct IOSurface ids = 4, 496 ms
  pool (avc1, 3840x2160): RETAIN every output: 240 frames ok, 0 errors […], distinct IOSurface ids = 240, 553 ms
```

- Released at once, the decoder cycles through **4 surfaces**. Retained, every frame gets a new surface: 240
  held 4K frames (about 3 GB) with no error and no stall. Nothing in VideoToolbox bounds what a client holds.
  [V-run]

## 4. DoNotOutputFrame, 1xRealTimePlayback, key frame + drain, Invalidate

Run: `B/p04_flags T/h264_1080_b.vts` (also HEVC 1080p and H.264 2160p).

```
  DoNotOutputFrame on samples 0..19 (sync): call error 0; callbacks for flagged samples: 20 (with image: 0, with error status: 0, infoFlags OR = 0x0, pts of last = 17000); later samples ok: 28/28, bit-identical luma to reference: 28/28; sync ms/frame: flagged 1.36, output 1.28
  async                     : 120 frames (2.00 s of media) in 64.9 ms = 1850 fps (30.8x real time), […]
  async + 1xRealTimePlayback: 120 frames (2.00 s of media) in 65.2 ms = 1840 fps (30.7x real time), […]
  key frame + drain (sync): session create 1.00 ms; DecodeFrame -> 0 in 8.02 ms (callbacks by then: 1); […] callbacks 1, status 0, image yes, pts 0
    second drain on empty session -> 0; decoding samples 1..8 after the drain (no new key frame): 8/8 ok
  key frame + drain (async+temporal): […] DecodeFrame -> 0 in 1.77 ms (callbacks by then: 0); FinishDelayedFrames -> 0 (callbacks: 0); WaitForAsynchronousFrames -> 0, total 7.82 ms; callbacks 1, status 0, image yes, pts 0
  Invalidate with frames in flight: fed 40 async, callbacks before Invalidate 37, when Invalidate returned (2.61 ms) 40, 200 ms later 40; ok 40, error callbacks 0 […]; so 0 frames never got a callback; DecodeFrame after Invalidate -> -12903
```

- **`kVTDecodeFrame_DoNotOutputFrame`**: the callback still fires, with status 0, a NULL image, the sample's
  pts, and **without** `kVTDecodeInfo_FrameDropped`. The frame is fully decoded: the frames after the flagged
  ones are bit-identical to a normal decode. It is not faster (1.36 vs 1.28 ms per frame). [V-run]
- **`kVTDecodeFrame_1xRealTimePlayback`** did not limit or change throughput (1840 vs 1850 fps; HEVC 2554 vs
  2555; 2160p 485 vs 484). Whether it lowers power was not measured. [V-run]
- **Key frame then drain**: one callback with the image. Synchronous: delivered inside the call (8.0 ms for a
  1080p H.264 IDR, 3.1 ms HEVC, 28.3 ms for 2160p H.264). Asynchronous: delivered by
  `WaitForAsynchronousFrames`. [V-run]
- **A drain does not reset the decoder.** After it, samples 1..8 decoded without a new key frame. The WebCodecs
  rule "a key frame is required after flush" is not enforced by VideoToolbox. [V-run]
- **`VTDecompressionSessionInvalidate` discards nothing.** It waited for the in-flight frames (2.6 ms at 1080p,
  9–10 ms at 2160p) and all 40 arrived with status 0. Afterwards `DecodeFrame` returns `-12903`
  (`kVTInvalidSessionErr`). [V-run]

## 5. Mid-stream change

Run: `B/p05_midstream T/h264_1080_b.vts <others…>` and the HEVC equivalent.

### 5.1 `VTDecompressionSessionCanAcceptFormatDescription`

| New description (session: 1080p High / Main, 8 frames decoded) | H.264 | HEVC |
|---|---|---|
| the same object; a second object from the same bytes | 1 | 1 |
| same bytes + a `ColorPrimaries` extension | 1 | 1 |
| same stream, built from parameter sets | 1 | **0** |
| same config record, half the declared dimensions | 0 | 0 |
| different parameter sets, same 1080p size (`…nocolor`) | **1** | **1** |
| same size, full range (`'420f'` output) | 0 | — |
| same size, 10-bit | — | 0 |
| 640x360, 1280x720, 3840x2160 | 0 | 0 |
| the other codec | 0 | — |

- Accepted when the output buffer geometry and pixel format stay the same; refused for any change of size,
  range, bit depth or codec. [V-run] The one odd row (HEVC, same stream via parameter sets → 0) shows the
  answer also depends on the description's extensions, so it must be asked, not predicted. [V-run]

### 5.2 Feeding it anyway

```
    -> h264_360_b.vts (avc1 640x360)
      samples carry the NEW format description          : first DecodeFrame error -12916; callbacks 0: ok 0, failed 0 (first status 0)
        ... then the base stream again from its key frame: first DecodeFrame error 0; callbacks 8: ok 8, failed 0 […]
      samples carry the OLD format description          : first DecodeFrame error 0; callbacks 8: ok 0, failed 8 (first status -12909)
      OLD description + new parameter sets in-band (IDR): first DecodeFrame error 0; callbacks 8: ok 0, failed 8 (first status -12909)
        ... then the base stream again from its key frame: first DecodeFrame error 0; callbacks 8: ok 0, failed 8 (first status -12909)
    -> h264_1080_main_nocolor.vts (avc1 1920x1080)
      samples carry the NEW format description          : first DecodeFrame error 0; callbacks 8: ok 8, failed 0 […]
      OLD description + new parameter sets in-band (IDR): first DecodeFrame error 0; callbacks 8: ok 8, failed 0 […]
        ... then the base stream again from its key frame: first DecodeFrame error 0; callbacks 8: ok 0, failed 8 (first status -12909)
```

- A sample whose description the session cannot accept is rejected **at the call** with `-12916`
  (`kVTFormatDescriptionChangeNotSupportedErr`), with no callback. The session is unharmed. [V-run]
- A sample that lies (old description, new bitstream) fails in the callback with `-12909`. [REFUTED, see Verification] [V-run]
- **In-band parameter sets are honoured**, for the same picture size: SPS/PPS prepended to the IDR as
  length-prefixed NAL units switched the decoder to the new stream (8/8 ok, H.264 and HEVC). The decoder then
  keeps those sets: going back to the first stream without sending its sets again fails with `-12909`. [V-run]
- In-band sets with a different size fail (`-12909`) and leave the session unable to decode even the original
  stream. [V-run]
- "ok" is not "correct": the 10-bit HEVC stream fed with the 8-bit description produced 8 frames with status
  0. The output was not checked and cannot be right. [V-run]
- VP9 reference scaling (`vp90-2-05-resize.ivf`) and an AV1 stream that grows mid-way
  (`av1-1-b8-03-sizeup.mkv`) fail with `-12909` from the change onward (section 10). [V-run]

### 5.3 Cost of replacing a session (median of 21)

| Stream | `VTDecompressionSessionCreate` | first key frame (sync) | `Invalidate` + release, frames in flight | total |
|---|---|---|---|---|
| H.264 1080p | 4.24 ms (3.60–4.99) | 8.07 ms | 2.16 ms | **14.5 ms** |
| HEVC 1080p | 4.62 ms | 3.19 ms | 1.97 ms | **9.8 ms** |
| H.264 360p | 4.52 ms | 1.88 ms | 1.29 ms | 7.7 ms |
| H.264 2160p | 11.88 ms (6.60–15.44) | 28.26 ms | 7.50 ms | **47.6 ms** |
| HEVC 2160p | 10.10 ms | 9.23 ms | 6.13 ms | **25.5 ms** |

- Building the format description costs 0.005 ms. [V-run]
- The **first** session of a process is much slower: 53.6 ms (`p07_hwsel spec`) and 67–74 ms (`p08_limits
  sessions`), against 1–5 ms afterwards. That first call starts the helper process (section 11). [V-run]

## 6. Bad input

Run: `B/p06_badinput T/h264_1080_b.vts` and `…hevc_1080_b.vts`, each also with `sw`. Synchronous and asynchronous
submission gave the same statuses in every case. In every case the **call returned 0** and the status arrived
in the **callback** with a NULL image. [V-run]

| Input | H.264 hardware | HEVC hardware | H.264 software | HEVC software |
|---|---|---|---|---|
| key frame cut to 50% | `-12909` | `-12909` | `-8969` | `-12909` |
| key frame, slice data cut, length prefix fixed | `-12909`, then `-12909` for each following sample | same | `-8969`, same | `-12909`, then following samples **status 0** |
| P frame cut after a good key frame | `-12909`, then `-12909` until the next key frame | same | `-8969`, same | **status 0 with an image** |
| 4096 random bytes | `-12909` | `-12909` | `-8969` | `-12909` |
| random payload behind a valid IDR header | `-12909` | `-12909` | `-8969` | `-12909` |
| 1-byte sample | `-12909` | `-12909` | `-8969` | `-12909` |
| Annex B start codes | `-12909` | `-12909` | `-8969` | `-12909` |
| non-key frames first | `-12909` each | **`-17694`**, info `0xa`, each | `-8969` each | **status 0** each |
| reference skipped (P never sent) | **status 0** for all 7 | `-12909` until the next key frame | status 0 | status 0 |
| **survives a data error?** (next key frame + 7 clean samples) | yes, 8/8 | yes: 5 ok + 3 × `-17694` info `0xa` | **no: `-8969` for all 8** | yes, 8/8 |

Verbatim examples:

```
      P frame, slice data cut to 50%:                            call ->      0 (infoOut 0x0); callbacks 1 [status -12909, info 0x0, image no]
        the 4 samples that follow it:                            first call error 0; callbacks 4: ok 0, not ok 4, FrameDropped flag 0 [#2 pts 2: status -12909 info 0x0 image no] […]
      samples 2..8 with sample 1 never sent:                     first call error 0; callbacks 7: ok 7, not ok 0, FrameDropped flag 0
 survives? next key frame + 7 clean samples: first call error 0; callbacks 8: ok 5, not ok 3, FrameDropped flag 3 [#58 pts 58: status -17694 info 0xa image no] [#59 pts 57: status -17694 info 0xa image no] [#60 pts 59: status -17694 info 0xa image no]
```

- **Hardware decoders report almost everything as `-12909`** (`kVTVideoDecoderBadDataErr`) and keep reporting
  it for every sample until the next key frame. They recover at that key frame without a new session. [V-run]
- **`-17694` (`kVTVideoDecoderReferenceMissingErr`) with `infoFlags = 0xa`** (`FrameDropped |
  SkippedLeadingFrameDropped`) is not an error in the stream. The HEVC encoder produced an open GOP: three
  frames after the second key frame in decode order have earlier pts and reference the previous GOP. Starting
  at that key frame, the hardware HEVC decoder drops exactly those three. The header describes this case.
  [V-run] [V-hdr] `SDK:…/VTErrors.h:113-118`
- **The hardware H.264 decoder does not detect a missing reference.** With the P frame skipped, all 7
  dependent frames came back with status 0 and an image. The same for the leading frames after a seek. The
  pictures cannot be right. [V-run]
- **The software H.264 decoder does not survive bad data.** After one `-8969` it failed every later sample,
  the next key frame included. `-8969` is the legacy code the header lists beside `-12909` ("c.f. -8969").
  [V-run] [V-hdr] `SDK:…/VTErrors.h:38`
- The software HEVC decoder conceals: truncated P frames and streams that start on a non-key frame return
  status 0 with an image. [V-run]

Portable error classes this maps to:

| Observation | Class for the ABI |
|---|---|
| create `-12906` (`kVTCouldNotFindVideoDecoderErr`); create `-12911` with Require-hardware | not supported (answer of `isConfigSupported`, or fall back) |
| create `-1000`, `-4`, `-8971`; callback `-8971`, `-12910`, `-6661` on every frame | invalid configuration (bad or missing `description`, zero size) |
| call `-12916` | host must reconfigure (new session); never guest-visible |
| callback `-12909` / `-8969` | data error for that chunk; decoder now needs a key frame; software H.264 also needs a new session |
| callback `-17694` + `FrameDropped` | frame dropped, not an error |
| callback status 0 with NULL image (`DoNotOutputFrame`) | completed, no output |
| call `-12903` | use after close: host bug |
| no callback at all, calls block (section 12) | decoder lost: host watchdog, new session |

## 7. Hardware selection and capability

### 7.1 `VTIsHardwareDecodeSupported`

Run: `B/p07_hwsel caps`

```
  VTIsHardwareDecodeSupported at process start                       : avc1=1 hvc1=1 muxa=1 dvh1=1 vp09=0 vp08=0 av01=1 mp4v=0 mp2v=0 mp1v=0 h263=0 jpeg=1 apcn=1 ap4h=1
  VTIsHardwareDecodeSupported after RegisterSupplemental('vp09')     : avc1=1 hvc1=1 muxa=1 dvh1=1 vp09=1 vp08=0 av01=1 mp4v=0 […]
  VTIsHardwareDecodeSupported after Register('vp08','av01') + ProVideo: […] vp09=1 vp08=0 av01=1 mp4v=0 […]
  VTIsStereoMVHEVCDecodeSupported = 1
```

Same as apple.md's table. Registering `'vp08'` does nothing. [V-run]

### 7.2 Decoder specification

Run: `B/p07_hwsel spec T/h264_1080_b.vts T/hevc_1080_b.vts T/h264_2160_b.vts T/hevc_2160_b.vts T/hevc_1080_main10_pq.vts`

```
== h264_1080_b.vts: avc1 1920x1080, 120 samples ==
  spec NULL                         create 0 (53.6 ms); UsingHardwareAcceleratedVideoDecoder=true (read status 0); 240/240 frames ok; 1920 fps […]
  spec Require=true                 create 0 (4.3 ms); UsingHardwareAcceleratedVideoDecoder=true (read status 0); 240/240 frames ok; 1928 fps […]
  spec Enable=false                 create 0 (1.4 ms); UsingHardwareAcceleratedVideoDecoder=(null) (read status -12900); 240/240 frames ok; 282 fps […]
  spec Enable=false, Require=true   create -> -12906
```

| Codec | `NULL` / Enable / Require | `Enable = false` | Enable=false + Require=true |
|---|---|---|---|
| H.264 1080p, 2160p | hardware | **software, works** | `-12906` |
| HEVC 1080p, 2160p, Main10 | hardware | **software, works** | `-12906` |
| VP9 (after registration) | hardware | **`-12906`: no software decoder** | — |
| VP9 before registration | `-12906` | | |
| AV1 | hardware | **`-12906`: no software decoder** | — |
| H.264 smaller than 64x64 | Require: **`-12911`**; `NULL`: silently software | software | |

- Hardware is the default, as the header says. [V-run] [V-hdr] `SDK:…/VTDecompressionProperties.h:140-152`
- **`UsingHardwareAcceleratedVideoDecoder` cannot be read on a software session**: `VTSessionCopyProperty`
  returns `-12900` (`kVTPropertyNotSupportedErr`), not false. The header comment says "assumed false by
  default". [V-run] [V-hdr] `SDK:…/VTDecompressionProperties.h:183`
- A software H.264 and a software HEVC decoder exist and are reachable with `Enable = false`. For VP9 and AV1
  no software decoder is reachable through the public key on this machine, although
  `AV1DecoderSW.bundle` exists (apple.md 2.7). [V-run]
- `mp4v`: `VTIsHardwareDecodeSupported` false. No MPEG-4 Part 2 stream was available: decode **untested**.

Software speed (from `p07_hwsel spec`, as fast as possible; CPU is in the helper process, see section 9):

| Stream | Hardware | Software |
|---|---|---|
| H.264 1080p | 1920 fps | 282 fps |
| H.264 2160p | 497 fps | **72 fps** |
| HEVC 1080p | 2600 fps | 2892 fps |
| HEVC 2160p | 658 fps | 1158 fps |

The software HEVC decoder is multi-threaded (over 10 cores busy in the helper at 2160p) and out-runs the
hardware on this chip; the software H.264 decoder runs on one core. [V-run]

### 7.3 `VTSessionCopySupportedPropertyDictionary` for a live session

Run: `B/p07_hwsel props T/h264_1080_b.vts` (and HEVC, and each with `sw`). 39 keys (H.264 hardware), 43 (HEVC
hardware), 38 (H.264 software), 37 (HEVC software). [V-run]

- Keys of the hardware H.264 session: `ActiveVideoResolution`, `ClientPID`, `ColorPrimaries`, `DecoderUsage`,
  `EnableIOFenceDecode`, `EnableSliceQpExtraction`, `ForgetCachedIOSurfaces`,
  `GeneratePerFrameHDRDisplayMetadata`, `ICCProfile`, `MaxAgeForOutputPixelBufferPool`, `MaxDecoderPixelRate`,
  `MaxFrameIDOfFramesInDecoder`, `MaxOutputPresentationTimeStampOfFramesBeingDecoded`, `MaximizePowerEfficiency`,
  `MinFrameIDOfFramesInDecoder`, `MinOutputPresentationTimeStampOfFramesBeingDecoded`, `NegotiationDetails`,
  `NumberOfFramesBeingDecoded`, `NumberOfFramesInDecoder`, `OnlyTheseFrames`,
  `OutputPoolRequestedMinimumBufferCount`, `PixelBufferPool`, `PixelBufferPoolIsShared`,
  `PixelTransferProperties`, `PoolPixelBufferAttributes`, `PoolPixelBufferAttributesSeed`, `PowerLogSessionID`,
  `RealTime`, `ReducedFrameDelivery`, `RequestRAWOutput`, `SuggestedQualityOfServiceTiers`, `TemporalLevelLimit`,
  `ThrottleForBackground`, `TransferFunction`, `UsingHardwareAcceleratedVideoDecoder`, `UsingMetalRegistryID`,
  `UsingSandboxedVideoDecoder`, `VideoResolutionAdaptationType`, `YCbCrMatrix`. [V-run]
- HEVC hardware adds `EnableVideoToolboxQoS`, `ExtraInLoopChromaFilter`, `RequestedMVHEVCVideoLayerIDs`,
  `SelectPixelFormatWithAlpha`, `WriteDirectlyToPlanesOfTargetCVPixelBuffer`. Software sessions add
  `ThreadCount` (value 3 for H.264, 0 for HEVC) and lack `UsingHardwareAcceleratedVideoDecoder` and
  `MaxDecoderPixelRate`. [V-run]
- Values read: `RealTime = 1`, `OnlyTheseFrames = AllFrames`, `PixelBufferPoolIsShared = 1`,
  `MaxAgeForOutputPixelBufferPool = 1`, `MaxDecoderPixelRate = 7365427200`, `UsingSandboxedVideoDecoder = 1` on
  all four. Many listed keys return `-12900` when read. [V-run]
- **Not** in the dictionary of these sessions: `ReducedResolutionDecode`, `ThreadCount` (hardware),
  `AllowBitstreamToChangeFrameDimensions`, `PropagatePerFrameHDRDisplayMetadata`,
  `SupportedPixelFormatsOrderedBy…`. Setting `AllowBitstreamToChangeFrameDimensions` returned `-12900` on VP9 and
  0 on AV1 (section 10). [V-run]
- Several keys are not in the public headers (`UsingSandboxedVideoDecoder`, `MaxDecoderPixelRate`,
  `ThrottleForBackground`, …). They are observations, not API. [V-run]

## 8. Limits

### 8.1 Concurrent hardware sessions

Run: `B/p08_limits sessions T/<stream>.vts 64`. Each session is created with Require-hardware, decodes 8
frames, and every older session decodes one more frame each round, so all stay mid-GOP and hold a frame.

```
== concurrent sessions: h264_2160_b.vts avc1 3840x2160, Require-hardware, cap 64 ==
  session #1 created in 74.0 ms, all 1 sessions decoding ok
  session #64 created in 0.9 ms, all 64 sessions decoding ok
  no failure: 64 sessions open and decoding (probe cap reached) after 5.1 s
  64 sessions fed round-robin for 2.08 s: 1216 frames = 584 fps aggregate = 9.1 fps per session (0.15 x 60 fps each); callback errors 0; process CPU 9% of one core
```

| Stream | Sessions open and decoding | Aggregate with 64 fed round-robin | One session alone (section 9) |
|---|---|---|---|
| H.264 1080p | 64, no failure | 2141 fps (33.5 per session) | 1960 fps |
| HEVC 1080p | 64, no failure | 2685 fps (42.0) | 2633 fps |
| H.264 2160p | 64, no failure | 584 fps (9.1) | 503 fps |
| HEVC 2160p | 64, no failure | 674 fps (10.5) | 662 fps |

- **No session-count limit was reached at the probe's cap of 64**, at 1080p or 2160p, for either codec. No
  error at create, at the call, or in a callback. [V-run]
- The limit is **throughput**: the hardware is shared, and 64 sessions together decode about as many frames
  per second as one session alone. On this chip that is roughly 35 simultaneous 1080p60 H.264 streams or 9
  simultaneous 2160p60 H.264 streams before frames arrive late. [UNSUPPORTED, see Verification] [V-run]
- Creating sessions 2..64 took about 1 ms each. [V-run]
- The limit across several processes, and on smaller chips, was not measured.

### 8.2 Dimensions

Run: `B/p08_limits dims <files>` for encoder-made streams and `B/p08_limits synth <w> <h> …` for H.264 sizes the
encoder refuses. The hand-written H.264 stream is one IDR whose macroblocks are all Intra16x16 DC with no
residual (flat grey), plus two all-skip P frames. It was validated first at 1920x1080 and 4096x4096
(`frames ok 3/3 … mean luma 128.0` with hardware and software). Its content is trivial, so these runs show
that the size is **accepted**, not that real content decodes at speed.

```
== hand-written H.264 16384x16384: avc1 16384x16384 (1048576 macroblocks/CTB-16 units, 3 samples, 1048610 bytes) ==
  require hardware  create 0, usingHW=yes; first call error 0; frames ok 3/3, callback errors 0 (first 0); output 16384x16384 '420v' mean luma 128.0; 131.7 ms/frame
== hand-written H.264 48x48: avc1 48x48 (9 macroblocks/CTB-16 units, 3 samples, 35 bytes) ==
  require hardware  create -> -12911
  default           create 0, usingHW=no; first call error 0; frames ok 3/3, […]
== hvc1_16384x8192.vts: hvc1 16384x8192 (524288 macroblocks/CTB-16 units, 4 samples, 8840469 bytes) ==
  require hardware  create 0, usingHW=yes; first call error 0; frames ok 4/4, callback errors 0 (first 0); output 16384x8192 '420v' mean luma 125.0; 56.6 ms/frame
```

| Size | H.264 hardware | H.264 software | HEVC hardware | HEVC software |
|---|---|---|---|---|
| 16x16, 48x48 | **create `-12911`** with Require; default uses software | ok | ok | ok |
| 64x64 | ok | ok | ok | ok |
| 4096x2304, 4096x4096 | ok | ok | ok (4096x4096) | ok |
| 5120x2880, 7680x4320, 8192x4320 | ok (hand-written) | ok | ok (8192x4320) | ok |
| 8192x8192 | ok (hand-written) | ok | ok | ok |
| 16384x2160 | ok (hand-written) | ok | ok | ok |
| 16384x8192 | — | — | ok | ok |
| 16384x16384 | **ok** (hand-written) | ok | **untested** (no stream) | untested |

- Nothing was rejected at the top end. The hardware H.264 decoder accepted 16384x16384 (a 402 MB output
  buffer per frame). [V-run]
- The only size limit found is the **64x64 minimum of the hardware H.264 decoder**. [REFUTED, see Verification] The hardware HEVC decoder
  decoded 16x16. [V-run] (Chromium's note about a 64x64 HEVC minimum on ARM, apple.md 2.7, does not hold here.)
- Real 4096x4096 content: H.264 hardware 18.4 ms/frame, software 68.3 ms/frame; HEVC hardware 8.1 ms/frame,
  software 7.0 ms/frame. [V-run]

## 9. Throughput and CPU

Run: `B/p09_throughput T/<stream>.vts` and the same with `sw`. Output format `'420v'` requested. "Helper" is the
`VTDecoderXPCService` that serves this process (section 11); its CPU is read with `proc_pid_rusage`. Work done
in the kernel by the hardware decoder driver is charged to neither process and is **not visible** here.

```
== h264_1080_b.vts: avc1 1920x1080 @ 60 fps, 11.7 Mbit/s, hardware decoder, output '420v' ==
  as fast as possible,   frame handle only:             600 frames in   0.31 s =   1960 fps ( 32.7x real time); CPU: this process  12.3%, helper  33.0%, sum  45.3% of one core; 0.23 ms CPU/frame; errors 0
  as fast as possible,   lock + memcpy both planes:     600 frames in   0.31 s =   1957 fps ( 32.6x real time); CPU: this process  21.6%, helper  30.6%, sum  52.2% of one core; 0.27 ms CPU/frame; errors 0; copied 3.1 MB/frame
  paced at stream rate,  frame handle only:             240 frames in   4.00 s =     60 fps (  1.0x real time); CPU: this process   1.6%, helper   4.2%, sum   5.8% of one core; 0.97 ms CPU/frame; errors 0
  paced at stream rate,  lock + memcpy both planes:     240 frames in   4.00 s =     60 fps (  1.0x real time); CPU: this process   2.3%, helper   4.4%, sum   6.7% of one core; 1.11 ms CPU/frame; errors 0; copied 3.1 MB/frame
```

**As fast as possible, asynchronous** (frames per second; in brackets, CPU of this process + helper as % of one core):

| Stream | Hardware, handle only | Hardware, lock + memcpy | Software, handle only |
|---|---|---|---|
| H.264 1080p60, 11.7 Mbit/s | 1960 fps, 32.7x (12.3 + 33.0) | 1957 fps (21.6 + 30.6) | 297 fps, 4.9x (2.7 + 98.2) |
| HEVC 1080p60, 7.3 Mbit/s | 2633 fps, 43.9x (14.1 + 33.0) | 2646 fps (26.5 + 33.1) | 2803 fps, 46.7x (23.9 + 619.7) |
| H.264 2160p60, 47.0 Mbit/s | 503 fps, 8.4x (5.3 + 17.2) | 499 fps (19.9 + 17.2) | **73 fps, 1.2x** (0.9 + 99.4) |
| HEVC 2160p60, 29.5 Mbit/s | 662 fps, 11.0x (9.2 + 29.5) | 657 fps (26.8 + 19.6) | 1222 fps, 20.4x (13.2 + 1091.7) |

An earlier run of the same command gave 1968 / 2643 / 502 / 663 fps for the hardware column.

**Paced at 60 fps** (CPU as % of one core: this process + helper = sum; two runs where both were taken):

| Stream | Hardware, handle only | Hardware, lock + memcpy both planes | Software, handle only |
|---|---|---|---|
| H.264 1080p60 | 1.6 + 4.2 = **5.8%** (earlier run 2.0 + 5.3 = 7.3%) | 2.3 + 4.4 = **6.7%** (3.1 + 5.7 = 8.8%) | 1.1 + 22.5 = 23.6% |
| HEVC 1080p60 | 1.6 + 4.1 = **5.7%** (7.5%) | 1.8 + 3.1 = 4.9% (8.3%) | 1.2 + 16.0 = 17.2% |
| H.264 2160p60 | 1.4 + 3.7 = **5.1%** (6.7%) | 4.7 + 6.0 = **10.8%** (8.7%) | 0.8 + 79.4 = 80.3%, and only 58 fps |
| HEVC 2160p60 | 1.4 + 3.9 = **5.3%** (4.2%) | 2.3 + 2.5 = 4.8% (6.2%) | 1.4 + 76.7 = 78.2% |

- Hardware decode at 60 fps costs **about 4–7% of one core in user space**, split roughly 1–2% in the client
  and 2.5–5% in the helper, and nearly the same at 1080p and 2160p. (`p11_oop`, 1080p60 over 3 s: 1.1% + 2.4% in
  one run, 1.8% + 4.8% in another.) [V-run]
- **The CPU copy of both planes costs little in the host.** In the client process: +0.2 to +1.1 points of a
  core at 1080p60 (3.1 MB per frame) and +0.9 to +3.3 points at 2160p60 (12.4 MB per frame). The sums move
  within the run-to-run noise (±2 points). It does not reduce throughput (1960 vs 1957 fps flat out), though flat out it does cost the client 9–18 more points of a core. [V-run]
- So a "zero-copy" frame path saves, **inside the host**, on the order of 1% of a core at 1080p60 and 1–3% at
  2160p60 on this machine. Whatever else the current path costs (apple.md section 1 reports 21% for the whole
  1080p60 pipeline) is not the host's `memcpy`. [V-run] for the numbers, [I] for the attribution.
- Software H.264 cannot play 2160p60 in real time (73 fps flat out, 58 fps when paced, 80% of a core). Software
  H.264 1080p60 costs about 24% of a core, software HEVC 1080p60 about 17%. [V-run]

## 10. VP9 and AV1

Vectors (each downloaded into its own directory under `<scratch>/vectors/`, parsed by `p10_vp9_av1.m`):
- AV1, from `https://storage.googleapis.com/aom-test-data/`: `av1-1-b8-00-quantizer-00.ivf`,
  `av1-1-b8-23-film_grain-50.ivf`, `av1-1-b10-23-film_grain-50.ivf`, `av1-1-b8-22-svc-L1T2.ivf`,
  `av1-1-b8-01-size-66x66.ivf`, `av1-1-b8-03-sizeup.mkv`.
- VP9, from `https://storage.googleapis.com/downloads.webmproject.org/test_data/libvpx/` (the URL in libvpx's
  `test/test.mk`): `vp90-2-00-quantizer-00.webm`, `vp90-2-08-tile-4x4.webm`, `vp92-2-20-10bit-yuv420.webm`,
  `vp90-2-02-size-66x66.webm`, `vp90-2-05-resize.ivf`, `vp90-2-22-svc_1280x720_3.ivf`.

Run: `B/p10_vp9_av1 <files…>` (exact lists in `run_all.sh`).

### 10.1 VP9

```
== vp90-2-00-quantizer-00.webm: VP9 profile 0, 8-bit, 352x288, […] ==
  VTIsHardwareDecodeSupported('vp09') before registration: 0
  BEFORE VTRegisterSupplementalVideoDecoderIfAvailable:      VTDecompressionSessionCreate -> -12906
  VTIsHardwareDecodeSupported('vp09') after registration: 1
  synthesized vpcC, default spec, sync:                      create 0, HW=yes sandboxed=yes; 2 samples in: call errors 0 (first 0); images out 2, […] output '420v' 352x288; pts ascending: yes; 2.9 ms/sample
  synthesized vpcC, Enable hardware = false:                 VTDecompressionSessionCreate -> -12906
  no vpcC (no extension atoms):                              VTDecompressionSessionCreate -> -8971
== vp92-2-20-10bit-yuv420.webm: VP9 profile 2, 10-bit, 160x90, […] 10 container samples = 11 frames (1 superframes, 1 hidden frames, 0 show_existing_frame) ==
  synthesized vpcC, default spec, sync:                      create 0, HW=yes sandboxed=yes; 10 samples in: […] images out 10, […] output 'p420' 160x90; […]
  superframes split into separate samples (hw default):      create 0, HW=yes sandboxed=yes; 11 samples in: call errors 0 (first 0); images out 11, ok-without-image 0, error callbacks 0 (first 0); […]
== vp90-2-05-resize.ivf: […] ==
  synthesized vpcC, default spec, sync:                      […] 10 samples in: call errors 0 (first 0); images out 3, ok-without-image 0, error callbacks 7 (first -12909); […]
```

- Session creation **fails with `-12906` until `VTRegisterSupplementalVideoDecoderIfAvailable('vp09')`** is
  called in the process. After it: hardware only. [V-run]
- A **synthesized 12-byte `vpcC`** (version 1, profile, level 10, bit depth/chroma/range byte, primaries,
  transfer, matrix, zero init size) is enough. Without `vpcC`, creation fails with `-8971`. [V-run]
- Profile 0 (8-bit) and profile 2 (10-bit) decode in hardware, 66x66 up to 1920x1080 tested. 10-bit output
  with no pixel format requested is `'p420'` again. [V-run]
- Output order is ascending pts, synchronous and asynchronous. [V-run]
- **Superframes must be submitted whole.** Splitting a superframe (hidden alt-ref + shown frame) into two
  samples does not fail: the hidden frame comes out as an **extra image** (11 images for 10 displayable
  frames). [V-run]
- Not supported by the hardware decoder: reference scaling / in-stream resize (`-12909` from the first resized
  frame, with or without `AllowBitstreamToChangeFrameDimensions`, which returns `-12900` on VP9), and spatial
  SVC (`vp90-2-22-svc…`: `-12909` on every sample). [V-run]
- `show_existing_frame`: none of the vectors used had one. **Untested.**

### 10.2 AV1

```
== av1-1-b8-23-film_grain-50.ivf: AV1 profile 0 level_idx 0 tier 0, 8-bit, max 352x288, mono 0, subsampling 11, film grain 1; 10 temporal units (1 carry a sequence header, 2 hold more than one frame, temporal delimiters present, up to 5 OBUs per unit) ==
  VTIsHardwareDecodeSupported('av01') = 1; av1C built here: 17 bytes with the sequence header OBU appended, 4 bytes without
  av1C + sequence header OBU, default spec, sync:            create 0, HW=yes sandboxed=yes; 10 samples in: call errors 0 (first 0); images out 10, ok-without-image 0, error callbacks 0 (first 0); output '420v' 352x288, […] pts ascending: yes; 1.5 ms/sample
  av1C + sequence header OBU, Enable hardware = false:       VTDecompressionSessionCreate -> -12906
  av1C 4 bytes only (no configOBUs):                         create 0, HW=yes sandboxed=yes; 10 samples in: call errors 0 (first 0); images out 10, ok-without-image 0, error callbacks 0 (first 0); […]
  no av1C at all:                                            VTDecompressionSessionCreate -> -8971
  temporal delimiter OBUs stripped from every unit:          create 0, […] images out 10, ok-without-image 0, error callbacks 0 (first 0); […]
  every OBU submitted as its own sample:                     create 0, […] 15 samples in: call errors 0 (first 0); images out 14, ok-without-image 0, error callbacks 1 (first -12909); […]
  starting at the 2nd temporal unit (no key frame / seq hdr): create 0, […] 9 samples in: call errors 0 (first 0); images out 0, ok-without-image 0, error callbacks 9 (first -12909); […]
```

- AV1 decodes in hardware with no registration call. 8-bit and 10-bit, film grain, temporal SVC (L1T2) and a
  66x66 picture all decoded (`images out` = number of temporal units, no errors). [V-run]
- **`av1C` does not need the sequence header OBU appended on this OS.** The 4-byte record alone creates the
  session and decodes every vector, as long as the first temporal unit carries the sequence header. With no
  `av1C` at all, creation fails with `-8971`. [V-run]
- `Enable = false` → `-12906`: no software AV1 decoder through the public specification key here. [V-run]
- **Temporal units must be submitted whole.** One sample per OBU: the lone sequence header fails with `-12909`
  and hidden frames come out as extra images (14 images for 10 units); on the L1T2 vector, whose frames are
  split into frame-header and tile-group OBUs, every sample fails (`33 samples in … error callbacks 33`).
  [V-run]
- Temporal delimiter OBUs are optional: stripping them changes nothing, and the Matroska vector has none.
  [V-run]
- Starting without the first unit: `-12909` for every sample until a key frame with a sequence header. [UNSUPPORTED, see Verification] [V-run]
- A stream whose size changes at a new sequence header (`av1-1-b8-03-sizeup.mkv`): 10 images, then `-12909`
  for the remaining 10 units, including with `AllowBitstreamToChangeFrameDimensions = true` (set returns 0).
  The header says output "will never exceed the dimensions specified in the format description". The host has
  to make a new session. [REFUTED, see Verification] [V-run] [V-hdr] `SDK:…/VTDecompressionProperties.h:380-396`
- Whether film grain is applied to the output was not checked.

## 11. Where decoding runs

Run: `B/p11_oop T/h264_1080_b.vts "" 3`, `… sw 3`, and both for HEVC.

```
== h264_1080_b.vts: avc1 1920x1080, default decoder, this pid=82755 ==
  helper processes before any VideoToolbox call: 5 VTDecoderXPCService, 8 VTEncoderXPCService system-wide (other clients' included).
  session: UsingHardwareAcceleratedVideoDecoder=true, UsingSandboxedVideoDecoder (undocumented key)=1 (status 0)
  helper processes right after VTDecompressionSessionCreate: 6 VTDecoderXPCService, […] Not present before this process touched VideoToolbox: [VTDecoderXPCService pid=82758 ppid=1 uid=501 cpu=0.038s]
  threads in this process while decoding (5): [621368 "(unnamed)"] [621379 "(unnamed)"] [621380 "(unnamed)"] [621382 "com.apple.coremedia.sharedRootQueue.47"] [621391 "com.apple.coremedia.sharedRootQueue.47"]
  ps: 82758     1 user          2.0  35280 /System/Library/Frameworks/VideoToolbox.framework/Versions/A/XPCServices/VTDecoderXPCService.xpc/Contents/MacOS/VTDecoderXPCService
  decoded 180 frames at 60 fps for 3.00 s: ok 180 err 0; CPU of this process 0.034 s = 1.1% of one core; CPU of the helper pid 82758 over the same interval 0.073 s = 2.4% of one core
  images loaded into this process by VideoToolbox use: 2 new (of 391). Codec-looking ones: (none)
```

- **A new `VTDecoderXPCService` process appears when a process creates its first decompression session.** Its
  parent is launchd (ppid 1), it runs as the same user, and it is not shared with other clients (five other
  instances were already serving other programs). It was still there 1.5 s after `Invalidate`. [V-run]
- **Every decoder tried ran there**: hardware and software H.264, hardware and software HEVC
  (`UsingSandboxedVideoDecoder = 1` on all four), and VP9 and AV1 (`sandboxed=yes`, section 10). [V-run]
- The CPU confirms it. Software H.264 at 1080p60: the client used 1.1–1.2% of a core, the helper 25–32%.
  Software HEVC: client 1.3–1.8%, helper 17–27%. [V-run]
- No codec bundle was loaded into the client: 0–2 new images, none codec-like. The client has 5 threads while
  decoding, two of them CoreMedia queue workers. [V-run]
- So on this machine the **slice data is parsed in the helper, not in the caller**. What still runs in the
  caller: building the format description (`CreateFrom…ParameterSets` parses the SPS there, section 2), and our
  own code. The private `VTIsSecTaskEntitledForInProcessH264AndVP9Decode` (apple.md section 9) implies an
  in-process mode for entitled callers; an unentitled command-line tool did not get it. [V-run] for the
  observation, [I] for the reading of the symbol.
- `responsibility_get_pid_responsible_for_pid` reports the same pid for the helper and for the probe (the
  application that launched the shell), so it does not identify the client. [V-run]

## 12. When the helper process dies

Not asked for, but it is the only "session lost" case that can be provoked here. `p12_helper_loss` kills its
**own** helper with `SIGKILL` while 30 frames are in flight, and runs every later call under a 5 s watchdog.

Run: `B/p12_helper_loss T/h264_1080_b.vts` (and HEVC).

```
== h264_1080_b.vts: avc1 1920x1080; this pid 93769; helper candidates 1 (pid 93777) ==
  kill(93777, SIGKILL) -> 0
  VTDecompressionSessionWaitForAsynchronousFrames: STILL BLOCKED after 5 s (abandoned on its thread)
  30 samples submitted async just before the kill:               DecodeFrame errors 0 (first 0); callbacks 27: ok 27, failed 0; distinct failure status/infoFlags: (none)
  5 more samples on the same session (sync): DecodeFrame STILL BLOCKED after 5 s
  VTSessionCopyProperty(UsingHardwareAcceleratedVideoDecoder) on the dead session: -> 0
  a frame retained from before the kill: lock -> 0, first luma byte 143
  VTDecompressionSessionInvalidate on the dead session: STILL BLOCKED after 5 s
  new VTDecompressionSessionCreate after the kill: -> 0 in 5.6 ms
  key frame + 7 on the NEW session:                              DecodeFrame errors 0 (first 0); callbacks 8: ok 8, failed 0; […]
  killed helper still listed: 0; a new VTDecoderXPCService appeared: pid 93874
```

- **No error is delivered.** 3 of the 30 in-flight frames never got a callback, with no error status, in both
  runs. [REFUTED, see Verification] No `kVTInvalidSessionErr` appeared anywhere. [V-run]
- **Calls on the dead session block**: `WaitForAsynchronousFrames`, a synchronous `DecodeFrame`, and
  `Invalidate` were all still blocked after 5 s. In an earlier run without the watchdog,
  `WaitForAsynchronousFrames` was still blocked after about 95 s (stack: `FigSemaphoreWaitRelative`). [UNSUPPORTED, see Verification] [V-run]
- Frames already delivered stay readable. [V-run]
- **A new session works at once** (5.6 ms and 30.4 ms to create; launchd starts a new helper) and decodes from
  the next key frame. [V-run]
- This is a killed process, not a sleep/wake or a decoder crash reported by the system. Those may deliver
  `-12903` or `-12911` as other engines expect (apple.md 2.6). [I]

## 13. Header reading: things apple.md did not record

- `VTDecompressionSessionDecodeFrameWithOptions` and `…WithOptionsAndOutputHandler` (macOS 15, iOS 18) take a
  per-frame options dictionary; the only public keys are `kVTDecodeFrameOptionKey_ContentAnalyzerRotation` and
  `…CropRectangle` (OS 26). Nothing there concerns ordering or timing. [V-hdr]
  `SDK:…/VTDecompressionSession.h:483-567`, `SDK:…/VTDecompressionProperties.h:517-537`
- `kVTDecodeInfo_FrameInterrupted` (1<<4): "decoded successfully but the decoded content was not provided … the
  imageBuffer … may either be NULL or contain only black pixels". Never seen in these probes. [V-hdr]
  `SDK:…/VTErrors.h:119-129`
- `VTDecompressionSessionCopyBlackPixelBuffer` returns a black buffer "in the same format that the session is
  decompressing to". [V-hdr] `SDK:…/VTDecompressionSession.h:305-318`
- A session created with a callback record cannot use the `…WithOutputHandler` variants, and the reverse.
  [V-hdr] `SDK:…/VTDecompressionSession.h:118, 229`
- `VTIsHardwareDecodeSupported` "returning true does not guarantee that hardware decode resources will be
  available at all times". [V-hdr] `SDK:…/VTDecompressionSession.h:327-328`

## Not testable here

- **Sleep/wake and GPU-switch invalidation.** The rules forbid sleeping the machine and this Mac has one GPU.
  `kVTInvalidSessionErr` was only seen from our own use-after-`Invalidate`. Section 12 is a stand-in, not the
  same event.
- iOS: backgrounding, the iOS decoder set, and everything about `AVAudioSession`.
- Chips without AV1 or VP9 hardware (M1/M2, Intel).
- Behaviour inside an App Sandbox or hardened-runtime host. The probes are unsigned command-line tools.

## Implications for the wasmer-media design

Numbers in brackets refer to the numbered implications in apple.md.

1. **CONFIRMS [1]: pass `description` through as raw bytes.** `avcC`, `hvcC`, a 4-byte `av1C` and a
   synthesized `vpcC` all work through `CMVideoFormatDescriptionCreate` + extension atoms, and H.264/HEVC
   decode bit-identically to the parameter-set path (sections 2, 10).
2. **CORRECTS [1]: the host cannot trust `codedWidth`/`codedHeight`.** VideoToolbox sizes the output from the
   format description and silently crops or pads the picture to it; H.264 with 0x0 fails every frame with an
   undocumented `-6661` [REFUTED, see Verification] (section 2). The host must derive the size from the bitstream (SPS, AV1 sequence
   header, VP9 key-frame header) or, for H.264/HEVC, build the description with
   `CreateFrom…ParameterSets`, which reads it from the SPS. The config's width and height become a check, not
   an input.
3. **CORRECTS [9]: colour is not read from the stream for us.** The decoder tags frames from the format
   description's extensions, else guesses by picture size and can be wrong (BT.601 for a 360p BT.709 stream,
   BT.709 for PQ) (section 3.3). The host must set the three extensions itself, from `config.colorSpace` or
   from the VUI. The parameter-set path does this for H.264/HEVC. `ColorInfoGuessedBy` on a frame means "the
   stream said nothing" [REFUTED, see Verification]: the ABI should report such frames' colour space as unspecified, not as BT.709. Range
   is reliable: it comes from the bitstream as `'420v'` vs `'420f'`.
4. **CONFIRMS [3], answers open question 2: the host reorders.** No flag combination gives presentation
   order, on hardware or software, H.264 or HEVC. `EnableTemporalProcessing` did nothing observable; do not
   set it expecting order. The streams here needed a depth of 2; the general depth must come from the SPS
   (section 1.1).
5. **CONFIRMS and EXTENDS [4]: asynchronous decode, on a thread the host owns.** Callbacks are serialized on a
   VideoToolbox queue and never run on the caller, even in "synchronous" mode. [REFUTED, see Verification] `DecodeFrame` blocks whenever 4
   frames are in flight (hardware), and always for software H.264, which ignores the async flag (sections 1.2,
   1.3). So `decode()` imports must enqueue to a per-decoder host thread and return; that thread may block.
   The callback must only move the frame handle into the output queue. `decodeQueueSize` is the host's own
   count; one callback arrives per submitted sample (errors and `DoNotOutputFrame` included), so the count
   stays exact, except in implication 12. [REFUTED, see Verification]
6. **EXTENDS [4]: `flush` and `reset` semantics are the host's.** `WaitForAsynchronousFrames` is the flush; it
   does not reset the decoder, so the host must itself require a key frame afterwards. `Invalidate` drops
   nothing: it delivers every in-flight frame first (2.6 ms at 1080p, 10 ms at 2160p), so `reset()` needs a
   generation number to discard late outputs (section 4). The reorder queue is emptied by flush and cleared by
   reset.
7. **CORRECTS [8] ("do not force a single format"): always request an explicit pixel format, chosen by bit
   depth.** With no request, 10-bit streams come out as packed `'p420'`, and with `MetalCompatibility` alone or
   PQ tags as lossless-compressed `'&8v0'` / `'&xv0'`; none of these can be mapped as plain planes (section
   3.1). Request `['420v','420f']` for 8-bit and `'x420'`/`'xf20'` for 10-bit: both stay on the decoder's own
   pool (`PixelBufferPoolIsShared = true`). Never pass `MetalCompatibility` without a format. Check
   `PixelBufferPoolIsShared` once per session to detect a hidden conversion. BGRA costs about +0.2–0.4 ms of
   pipeline time per 1080p frame and a 2.7x larger buffer (section 3.4); offer RGBA only as an explicit
   `copyTo` conversion.
8. **EXTENDS [5]: frame geometry in the ABI.** A 1080p frame is 1920x1080 with the 8 padding rows hidden as
   extended pixels; clean rect = buffer; stride was the row size at 1920 and 3840 (section 3.2). So on Apple
   `codedHeight = 1080`, not 1088. The ABI must carry per-plane stride and size from the buffer and must not
   let guests assume 16-aligned coded sizes or contiguous Y/UV (the current device's "Y then UV contiguous"
   fast path depends on layout the header does not promise [I]).
9. **EXTENDS [7], [19]: cap the frames a guest may hold.** The decoder cycles 4 surfaces when frames are
   released and allocates a new one for every frame that is held, without limit: 240 held 4K frames is about
   3 GB (section 3.5). The host needs a per-decoder (and per-guest) limit on outstanding `VideoFrame` handles,
   and back pressure when it is reached.
10. **CORRECTS [12]: error handling, with observed codes.** Use the table in section 6.
    - `-12909` (and `-8969` from software H.264) is a data error; the hardware decoders then fail every sample
      until the next key frame and recover there without a new session. Software H.264 never recovers: make a
      new session.
    - `-17694` with `FrameDropped` is a drop (HEVC open-GOP leading frames after a seek). CONFIRMS [12].
    - Hardware H.264 returns status 0 with a wrong picture when a reference is missing, and software HEVC
      conceals truncation. The host must do its own "key frame required" tracking (after configure, flush,
      reset, and any error) and cannot rely on VideoToolbox to reject delta frames.
    - Errors arrive in the callback with the call returning 0. Only `-12916` and `-12903` come from the call.
    - Bad config records are often accepted at create and fail on every frame (`-8971`, `-12910`, `-6661`):
      treat a first-frame failure with those codes as a configuration error.
11. **EXTENDS [12], [20]: a watchdog for decoder loss.** When the helper process died there was no error:
    callbacks stopped, and `DecodeFrame`, `WaitForAsynchronousFrames` and `Invalidate` blocked for at least 5 s
    (once 95 s) [UNSUPPORTED, see Verification] (section 12). The host must never call these from a thread it cannot lose, must time out an
    outstanding frame, abandon the session object, create a new one (5–30 ms) and replay from the last key
    frame or signal "resume at key frame". Sessions must be disposable without calling into them.
12. **CONFIRMS and CORRECTS [10]: capability and hardware preference.**
    - VP9 needs `VTRegisterSupplementalVideoDecoderIfAvailable('vp09')` once per process; before it, create
      fails with `-12906` (section 10.1). CONFIRMS.
    - `prefer-hardware` → Require key; `prefer-software` → `Enable = false`, which exists **only for H.264 and
      HEVC**. For VP9 and AV1 it returns `-12906`, so `isConfigSupported({hardwareAcceleration:
      "prefer-software"})` is false for them unless the host bundles a decoder. CORRECTS (apple.md assumed the
      mapping was uniform).
    - Reading `UsingHardwareAcceleratedVideoDecoder` on a software session fails with `-12900`; treat any
      failure as "software". CORRECTS.
    - Require-hardware fails for H.264 below 64x64 (`-12911`) [REFUTED, see Verification]; the default silently uses software. A
      no-preference config should use the default spec and report what it got.
    - `isConfigSupported` should end with a real session creation: `VTIsHardwareDecodeSupported` says nothing
      about sizes or profiles.
13. **CONFIRMS [11], narrows open question 1: bundle software VP9/AV1 (and VP8).** On this machine
    VideoToolbox offers no software VP9 or AV1 decoder to a third-party process even on request. Whether a
    Mac without the hardware gets one by default is still untested.
14. **CORRECTS apple.md 2.1 (AV1 `av1C`): the sequence header need not be appended** on macOS 27 / M5 Max. The
    4-byte record works when the first temporal unit carries the sequence header. Appending it is harmless and
    may still be needed on older systems [I]; the host can do so when the guest's `description` has none.
15. **CONFIRMS [2]: whole access units, and the host must enforce it.** Split VP9 superframes and AV1 temporal
    units do not fail cleanly: hidden frames come out as extra pictures (section 10). Annex B input fails with
    `-12909` (section 6). The host must convert Annex B and should count frames per chunk only if it wants to
    detect guest mistakes. Temporal delimiters may be present or absent.
16. **EXTENDS [2]: `avc3`/`hev1`-style in-band parameter sets work, with a trap.** Same-size in-band sets are
    picked up, but the decoder then keeps them and the description on later samples does not restore the old
    ones (section 5.2). Simplest rule for the host: on every key frame, if in-band sets or the description
    changed, compare size and format; same → continue (in-band sets present) or re-send sets in-band; different
    → new session.
17. **EXTENDS (apple.md 2.1, mid-stream): reconfiguration is a new session, and it is cheap.** A change of size,
    range, bit depth or codec is refused (`CanAcceptFormatDescription` = 0, `-12916` at the call). VP9 resize
    and AV1 size-up fail with `-12909`. [REFUTED, see Verification] Replacing a session costs 10–15 ms at 1080p and 25–48 ms at 2160p
    including the first key frame (section 5.3). `configure()` on a live decoder should drain, drop the session
    and create the next lazily.
18. **EXTENDS: warm up at host start.** The first session of a process costs 54–74 ms because the helper
    process is started; later ones 1–5 ms (sections 5.3, 8.1). Create and drop one session when the media
    host initialises, or accept the delay on the first `configure`.
19. **Answers open question 3 (this chip): limit by pixel rate, not by session count.** 64 hardware sessions
    at 2160p opened and decoded with no error; together they produce one session's throughput (about 2000 fps
    of 1080p H.264, 500–660 fps of 2160p) (section 8.1). There is no "too many decoders" error to surface. [UNSUPPORTED, see Verification]
    The host should budget decoded pixels per second per guest and report overload as dropped or late frames.
    Dimension limits must also be the host's own: the hardware accepted 16384x16384 H.264 (402 MB per frame)
    (section 8.2).
20. **EXTENDS [5]: what zero-copy is worth.** Hardware decode at 60 fps costs about 4–7% of a core in user
    space (client + helper), at 1080p and 2160p alike. Copying both planes in the host adds about 1 point at
    1080p60 and 1–3 points at 2160p60 (section 9). Frame handles are still the right design (they also remove
    the guest-side upload and buffers), but the host `memcpy` is not where the current 21% goes, and a `copyTo`
    path is affordable as a fallback.
21. **CORRECTS [19], answers open question 11 (this machine): decoding is already out of process.** Hardware
    and software H.264/HEVC, VP9 and AV1 all ran in a per-client `VTDecoderXPCService`; no decoder code was
    loaded into the caller (section 11). The in-process attack surface is the config-record path (CoreMedia's
    SPS parsing when `CreateFrom…ParameterSets` is used, our own `avcC`/`hvcC` splitting) and our framing
    code. Moving the media host out of the launcher still protects against those and against a hung session
    (implication 11), but not against "the bitstream is parsed in our process", which is not the case here.
22. **EXTENDS: `DoNotOutputFrame` and `1xRealTimePlayback`.** Decode-only pre-roll works and keeps references
    exact, but saves no time and still produces a callback (status 0, NULL image) that the host must count.
    `1xRealTimePlayback` had no measurable effect on throughput; set it only if a power measurement shows a
    gain.

## Still open

1. `kVTInvalidSessionErr` in the wild: what a session delivers on sleep/wake, display or GPU change, and on a
   decoder crash the system notices (as opposed to a killed helper). Whether blocked calls ever return.
2. The same probes on a Mac without AV1/VP9 hardware (M1/M2, Intel) and on older macOS: default AV1 and VP9
   behaviour, whether `av1C` then needs the sequence header, session limits, the 4-frame in-flight window.
3. The limit on concurrent sessions across several processes and above 64, and the encode + decode mix.
4. Reorder depth in general: does the hardware ever hold frames back (it did not here), and is the SPS-derived
   depth always enough for streams from other encoders (x264 with many B-frames, field-coded content)?
5. Row stride for widths that are not multiples of 64, and odd sizes; whether the clean rect is ever smaller
   than the buffer (cropped SPS with offsets, HEVC conformance windows).
6. HDR metadata: mastering display and content light level attachments from SEI versus extensions, and
   `PropagatePerFrameHDRDisplayMetadata` (the key was not in the supported-property dictionary here).
7. HEVC with alpha (`'muxa'`), Dolby Vision, MV-HEVC, 4:2:2 and 4:4:4, 12-bit: output formats and hardware use.
8. VP9 `show_existing_frame`, VP9 profile 1/3, AV1 film grain correctness, AV1 with a new sequence header of
   the same size, AV1 spatial layers and operating points.
9. MPEG-4 Part 2 and VP8: no test streams; decode untested.
10. Power: whether `RealTime = false`, `MaximizePowerEfficiency` or `1xRealTimePlayback` change energy use.
    Kernel-side decode cost is invisible to `rusage`; `powermetrics` needs privileges.
11. The cost of the sample hand-off itself (apple.md open question 9): whether a `CMBlockBuffer` over guest
    memory is safe, and what the copy to the helper costs at high bitrates.
12. Behaviour under the App Sandbox and with the hardened runtime: whether the helper lookup needs an
    entitlement or a sandbox rule, and whether an entitled host gets in-process decoders.

## Verification (independent pass)

Done 2026-11-11 on the same machine (macOS 27.0 build 26A428, Apple M5 Max) by a second researcher whose brief
was to refute this report. Tags as in section 0; every [V-run] below is this pass's own observation and holds
for this OS and chip only. `V` = `$SCRATCH/vt/verify-decode`.
The machine was busier than during the original runs (`uptime` load averages between 9 and 50), so timings
here are, if anything, pessimistic. The text above this section is unchanged except for the inserted markers
`[REFUTED, see Verification]` and `[UNSUPPORTED, see Verification]`.

The verifier's own probes are not in the repository (the brief allowed no other repository change). Their
sources are in `V/src/` (`x_extra.m`, `x_more.m`, `x_geom.m`, `x_release.m`, `x_release_long.m`, `slices.py`,
and `x_p10_dims.m` / `x_p08_dc.m`, which are copies of `p10_vp9_av1.m` / `p08_limits.m` with a few added lines),
binaries in `V/bin/`, outputs in `V/out_x_*.txt`. Build: the report's clang line with
`-I<probes>/decode V/src/<name>.m -o V/bin/<name>`.

### V.1 Rebuild and re-run of the report's probes

`sh <probes>/decode/build.sh V` built all 13 sources with no diagnostics. `sh <probes>/decode/run_all.sh V`
regenerated every stream and ran every command in 4 min 01 s (`sh … 18.18s user 7.38s system 10% cpu 4:01.48
total`). The twelve VP9/AV1 vector files the author had already downloaded were reused through a symlink; they
were not downloaded again. Each new `V/out_*.txt` was compared with the author's `out_*.txt` after masking
times, thread ids, pids and pointers.

| Probe | Result of the re-run |
|---|---|
| `mkstream` | Same streams: same sizes, `pts-decreasing steps=58` / `60`, `max frames held for reorder=2`, same three encoder refusals (`-10279`, `-10279`, `-12902`). |
| `p01_order` (8 runs) | Reproduced. All 16 flag/codec/decoder combinations print `presentation order: NO; equals decode order: YES; reorder depth … 2`. The order check does compare callback timestamps. Only timing and which `DecodeFrame` call a callback overlapped differ. |
| `p02_fmtdesc` | Reproduced line for line, including both luma hashes and every status code. |
| `p03_pixbuf attrs / color / pool` | Formats, sharing flags, geometry, attachments and surface counts reproduced exactly. Cost figures differ (see R1). |
| `p04_flags` | Reproduced (37 or 36 callbacks before `Invalidate`, 40 after, `-12903` afterwards). |
| `p05_midstream` | Tables 5.1 and 5.2 reproduced exactly. Table 5.3 did **not** reproduce for session creation (R1). |
| `p06_badinput` (4 runs) | Reproduced exactly: every status in the section 6 table, hardware and software; synchronous and asynchronous sections identical. |
| `p07_hwsel caps / spec / props` | Reproduced: same capability line, `-12906` and `-12900` in the same places, 39 / 43 / 38 / 37 keys, same values. |
| `p08_limits sessions / synth / dims` | Reproduced: 64 sessions with no failure four times; aggregates 2099 / 2708 / 571 / 656 fps (report 2141 / 2685 / 584 / 674); every size accepted or refused as reported. |
| `p09_throughput` | Hardware reproduced within 3% (1925 / 2572 / 492 / 650 fps; paced sums 4.3–5.1%, copy adds 0.3–1.5 points). Software did not reproduce in speed (R1). |
| `p10_vp9_av1` (2 runs) | Reproduced line for line. |
| `p11_oop` (4 runs) | Reproduced: one new `VTDecoderXPCService` per run, `UsingSandboxedVideoDecoder=1` four times, client 1.7–1.9% and helper 3.2–3.6% (hardware), helper 32.9% / 21.5% (software H.264 / HEVC), no codec image loaded. |
| `p12_helper_loss` (2 runs) | Partly reproduced. H.264: `callbacks 26: ok 26` (4 missing, report 3), the three calls `STILL BLOCKED after 5 s`. HEVC: `VTDecompressionSessionWaitForAsynchronousFrames: returned 0 after 11.4 ms` and `callbacks 30: ok 30` (the kill landed after all 30 had finished), then `DecodeFrame` and `Invalidate` blocked. New session `-> 0 in 92.8 ms` and `-> 0 in 5.3 ms`. See R2. |

Source review of the probes found the measurements to be what the report says, with these limits:
- `p02`: "bit-identically" rests on the luma plane of frame 0 only (`if ((intptr_t)frame == 0)`); chroma and
  later frames are not hashed. `p04`: the "bit-identical luma" hash samples every fourth pixel in each direction.
- `p04`: the "flagged 1.36 vs output 1.28 ms" comparison is confounded: the flagged set (samples 0..19) contains
  the key frame, which alone takes about 8 ms. The conclusion survives a cleaner test (V.4).
- `p06`: "the pictures cannot be right" was asserted, not measured (measured now, V.4).
- `p08 sessions`: all 64 sessions are fed from one thread; `p08 synth`: flat grey (luma 128) is also what a
  concealing decoder would output, so "mean luma 128.0" cannot tell a real decode from concealment (checked now, V.4).
  The "validated first at 1920x1080 and 4096x4096" command is not in `run_all.sh` (it does reproduce: `mean luma 128.0`
  six times).
- `p09`: CPU is taken over the right interval (`getrusage` and `proc_pid_rusage` around the timed loop, after a
  warm-up), and "hardware" is read back from the session property in `p01`, `p03`, `p07`, `p08`, `p10`, `p11`.
  The copy goes to one reused destination buffer, which flatters it slightly.
- `p12`: the probe prints its callback count *before* it calls `Invalidate` and never looks again, and its
  watchdog is 5 s. Both hide what happens next (R2).

### V.2 Header citations

Every [V-hdr] citation (19 distinct locations) was opened at the cited lines, plus the constants the report names
without a tag. Every quotation is accurate: `VTDecompressionSession.h:59`, `:118`, `:229`, `:268-272`, `:292-297`,
`:305-318`, `:327-328`, `:483-567`; `VTErrors.h:38`, `:39`, `:90-94`, `:113-118`, `:119-129`;
`VTDecompressionProperties.h:56-67`, `:140-152`, `:183`, `:380-396` (cited twice), `:517-537`;
`CVPixelBuffer.h:155-157`. Also checked: `-12900`, `-12903`, `-12906`, `-12911`, `-12916`, `-17694`
(`VTErrors.h:29, 32, 35, 40, 46, 64`), the flag values 0x1 / 0x8 and 0x2 / 0x4 / 0x8, and that
`kVTDecodeFrameOptionKey_` has exactly two public keys. Four notes:
- `VTDecompressionProperties.h:374-396` is the documentation of a property "only supported by video decoders for
  bitstream formats which have a provision for specifying output dimensions per-frame, such as AV1". It speaks of
  padding when the *bitstream changes* the frame size. It says nothing about cropping, and nothing about an
  H.264 description with wrong dimensions. "The header agrees" in section 2 is a reading, not a citation. [V-hdr]
- `-6661` is in the SDK: `kCVReturnInvalidArgument = -6661`, `SDK:CoreVideo.framework/Headers/CVReturn.h:66`.
  [V-hdr] It is a CoreVideo error (plausibly the 0x0 output buffer that cannot be created [I]), not an
  undocumented one.
- `'p420'` is not declared anywhere in `CVPixelBuffer.h` (the packed names there are `'&xv0'`, `'-xv0'`, …).
  The report's description of it as "packed 10-bit" is an observation from `bytesPerRow`, not a header fact. [V-hdr]
- `codecExtensionNotFoundErr` is not in this SDK's `MacErrors.h`; the report's [I] tag on `-8971` is right.

### V.3 Refuted, with corrections

**R1. "Timings were stable across repeats to roughly ±20%" (section 0).** Not on re-run.
`VTDecompressionSessionCreate` at 1080p measured 0.74–0.92 ms here against 3.35–4.62 ms in the author's own
output (`h264_1080_b.vts … VTDecompressionSessionCreate 0.79 ms (min 0.74, max 0.94)`; report 4.24 ms), so the
1080p totals of table 5.3 are 10.5 / 5.3 / 3.4 ms, not 14.5 / 9.8 / 7.7 ms; the 2160p rows did reproduce (48.3 and
24.1 ms). Software decode was 35–55% slower under load (H.264 1080p 189 fps, HEVC 1080p 1740, H.264 2160p 51,
HEVC 2160p 542; report 297 / 2803 / 73 / 1222), and paced software CPU was 32.7% / 20.3% of a core (report 24% /
17%). The 2160p cost column of 3.4, called too noisy to rank, was clean here: native 2.02–2.05 ms, `'BGRA'`
2.48–2.50 ms. Hardware throughput is the only timing that held within a few percent. **Correction:** treat every
absolute time except hardware frames-per-second as good to a factor of two at best; "replacing a session costs
10–15 ms at 1080p" should read "5–15 ms". [V-run]

**R2. Section 12: "No error is delivered", "never got a callback", calls "block".** True only inside the probe's
5 s window and only while nothing calls into the session. `V/bin/x_release` and `x_release_long` kill the
probe's own helper with 4 frames outstanding (same identification rule as `p12`), then make exactly one call
under a 5 s or 100 s watchdog. The lines below are verbatim but come from several runs, one per kind of call
(`V/out_x_release*.txt`):

```
  waited 3000 ms more with no call into the session: callbacks 46 of 50
  teardown call made on thread tid 852685
    late callback #46: sample idx 49, 0.2 ms after the teardown call started: status 0, infoFlags 0x2, image NULL, thread tid 852685 "(unnamed)" queue "connection_queue"
    […three more, idx 48, 47, 46, same status, same thread…]
  VTDecompressionSessionInvalidate: returned after 10051.9 ms
  CFRelease(session) with no Invalidate, frames still outstanding: returned after 10064.8 ms
  VTDecompressionSessionWaitForAsynchronousFrames on the dead session: returned 0 after 10054.3 ms
    late callback #50: sample idx 50, 10065.2 ms after the teardown call started: status -17696, infoFlags 0x2, image NULL, thread tid 861175 "(unnamed)" queue "com.apple.root.user-initiated-qos"
  synchronous VTDecompressionSessionDecodeFrame on the dead session: returned 0 after 10065.4 ms
  a further synchronous DecodeFrame on the same session: returned 0 after 1.4 ms
  now the next key frame (sample 57) + 7 on the SAME session object:
    late callback #52: sample idx 57, 10165.1 ms […]: status -17696, infoFlags 0x2, image NULL, thread tid 866263 […]
    late callback #53: sample idx 58, 10178.1 ms […]: status 0, infoFlags 0x0, image yes, thread […] queue "vtdecoder-callback-queue-0x102ac6f40"
  -> returned, call errors 0; UsingHardwareAcceleratedVideoDecoder read status 0 value true; killed helper listed 0; new VTDecoderXPCService processes since start (not the killed one): 1
```

**Correction** [V-run]:
1. With no call into the session, the outstanding frames get no callback (3 s observed). This part stands.
2. The *next* call of any kind (`DecodeFrame`, `WaitForAsynchronousFrames`, `Invalidate`, or the final
   `CFRelease`) first delivers every outstanding frame as a callback with **status 0, `kVTDecodeInfo_FrameDropped`
   (0x2), NULL image**, in reverse order, **on the calling thread**, within 0.6 ms.
3. That call then blocks for **10.05–10.07 s** (five runs) and returns 0. It is a timeout, not a hang. The 95 s
   figure was not reproduced and no probe or output of the report contains it.
4. An error *is* delivered: a frame submitted to the dead session comes back after the timeout with
   **`-17696` (`kVTVideoDecoderUnknownErr`, `VTErrors.h:66`) + FrameDropped**, on the submitting thread.
5. After the timeout the **same session object works again** on a new helper: a non-key frame gives `-12909`
   in 1.4 ms, and after the next key frame, frames decode with images (H.264: 7 of 7; HEVC: 3 leading frames
   `-17694`, then 4 of 4). The key frame itself was reported `-17696` + FrameDropped in both runs, so that one
   picture is lost; whether the H.264 pictures after it are correct was not checked.
6. The number of frames lost depends on timing: 4, 3 or 0 in different runs, not "3 in both runs".

**R3. "The callback never runs on the submitting thread" (1.2) and "never run on the caller" (implication 5).**
True for every healthy session tried. False in the path of R2: the drop callbacks ran on the thread that called
`Invalidate` / `CFRelease` / `WaitForAsynchronousFrames`, and the `-17696` callback of a synchronously submitted
sample ran on the submitting thread (same `tid` printed by caller and callback). **Correction:** "runs on the
session's callback queue while the decoder is alive; may run on any thread that calls into the session once the
helper is gone". The host's callback must therefore not take a lock that its own teardown or decode path holds.
[V-run]

**R4. Implication 5: "one callback arrives per submitted sample …, so the count stays exact, except in
implication 12."** The cross-reference is wrong (helper loss is implication 11). A sample refused at the call
(`-12916`, `-12903`) gets no callback, by the report's own section 5.2 (`first DecodeFrame error -12916;
callbacks 0`). And per R2 the helper-loss case does *not* break the count once anything calls into the
session: the missing callbacks arrive as FrameDropped. **Correction:** "one callback per sample whose
`DecodeFrame` call returned 0; after helper loss the outstanding ones arrive as status 0 + FrameDropped + NULL
image on the next call into the session". The host must test the FrameDropped bit: status 0 with a NULL image is
no longer only "`DoNotOutputFrame` completed". [V-run]

**R5. Section 10.2 / implication 17: an AV1 size increase "has to" get a new session.** It fails only when the
format description declares the smaller size. `VTP_W=1280 VTP_H=720 V/bin/x_p10_dims …/av1-1-b8-03-sizeup.mkv`
(description 1280x720, the stream goes 352x288 → 1280x720; the constant fields `create 0, HW=yes sandboxed=yes;`
and `call errors 0 (first 0);` are cut from the lines):

```
  av1C + sequence header OBU, default spec, sync: 20 samples in: images out 20, error callbacks 0 (first 0); output '420v' 1280x720, 1 distinct buffer sizes (last 1280x720)
  av1C 4 bytes only (no configOBUs): 20 samples in: images out 20, error callbacks 0 (first 0); output '420v' 352x288, 2 distinct buffer sizes (last 1280x720)
```

Same with 1920x1080 declared. **Correction:** an AV1 session decodes across a new sequence header of a different
size as long as the description's dimensions are at least the largest picture; this is what
`VTDecompressionProperties.h:390` says ("never exceed the dimensions specified in the format description").
The trap is in the buffers: with the sequence header inside `av1C`, the 352x288 pictures come out in buffers of
the *declared* size with `cleanRect` equal to the whole buffer (`buffer 1920x1080 cleanRect 1920x1080`), so the
host cannot see where the picture ends; with the 4-byte `av1C` they come out at their true size but with
`displaySize 512x288`. A new session per size remains the simpler rule, but it is a choice, not a necessity.
The VP9 half of the sentence stands (V.5). [V-run]

**R6. "64x64 minimum of the hardware H.264 decoder" (7.2, 8.2, implication 12).** `V/bin/x_p08_dc synth …`
(each pair of output lines joined into one):

```
== hand-written H.264 49x49: […] ==   require hardware  create 0, usingHW=yes; […] frames ok 3/3
== hand-written H.264 63x63: […] ==   require hardware  create 0, usingHW=yes; […] frames ok 3/3
== hand-written H.264 64x48: […] ==   require hardware  create -> -12911
== hand-written H.264 1920x48: […] ==  require hardware  create -> -12911
== hand-written H.264 48x1080: […] ==  require hardware  create -> -12911
```

**Correction:** hardware H.264 is refused when *either* dimension is 48 or less (16 and 48 tried); 49x49,
56x56 and 63x63 are accepted. The limit is per dimension and lies between 48 and 49 pixels (four macroblocks
coded), not at 64. [V-run]

**R7. Section 5.2: "a sample that lies … fails in the callback with `-12909`".** Not always, in the report's own
output: `-> h264_1080_fullrange.vts … samples carry the OLD format description: … callbacks 8: ok 8, failed 0`.
`V/bin/x_extra inband T/h264_1080_b.vts T/h264_1080_fullrange.vts` compared those pictures with a native decode
of the full-range stream:

```
  OLD description, no in-band sets: status-0 frames 8/8 […] all-plane hash equal to a native decode of the other stream: 0; worst mean |luma diff| 2.79
  OLD description + in-band sets on the IDR: status-0 frames 8/8 […] hash equal […]: 0; worst mean |luma diff| 2.79
```

**Correction:** a mismatch that the old parameter sets can still parse returns status 0 with wrong output (here
full-range samples in a buffer labelled `'420v'`). An in-band SPS that changes only the range flag is accepted
and *ignored*: the buffer format and the values stay as the session was created. So "range comes from the
bitstream" (3.3, implication 3) means "from the parameter sets the session was created with". [V-run]

**R8. Implication 2: "an undocumented `-6661`".** It is `kCVReturnInvalidArgument` (V.2). [V-hdr]

**R9. Implication 3: "`ColorInfoGuessedBy` on a frame means 'the stream said nothing'".** The report's own
section 3.3 shows the opposite: `h264_360_b.vts` carries a BT.709 VUI (the parameter-set path reads it:
`format description from parameter sets -> primaries=ITU_R_709_2 …`) and still gets
`ColorInfoGuessedBy=VideoToolbox` with SMPTE-C / BT.601 when the description has no colour extensions.
**Correction:** it means "the *format description* had no colour extensions". It equals "the stream said
nothing" only if the host always copies the VUI into the description. [V-run, re-run of `p03 color`]

### V.4 Unsupported as tagged

- **"roughly 35 simultaneous 1080p60 … or 9 simultaneous 2160p60 … before frames arrive late. [V-run]" (8.1).**
  This was arithmetic (aggregate fps / 60), not a measurement. Measured now with `V/bin/x_more paced` (one
  thread per session, each paced at 60 fps, lateness = callback time minus the sample's due time). With every
  session's key frames coinciding: `16 sessions … later than 3 periods: 7 (0.2%)`, `24 sessions … 400 (9.3%)`,
  `30 sessions … 1132 (21.0%)`; 2160p `6 sessions … 51 (4.7%)`, `10 sessions … 589 (32.7%)`. With key frames
  spread across the GOP (`VTP_SPREAD=1`): `30 sessions … later than 1 frame period: 0 (0.0%) … worst lateness
  14.8 ms`, `34 sessions … 1892 (23.2%), later than 3 periods: 0 (0.0%)`; 2160p `9 sessions … later than 1 frame
  period: 1314 (60.8%), later than 3 periods: 0 (0.0%); worst lateness 42.3 ms`. So the figures hold as a
  ceiling when key frames do not coincide and the consumer tolerates up to 3 frames of delay; a 2160p H.264 key
  frame alone (28 ms) is later than one frame period. [V-run]
- **"still blocked after about 95 s (stack: `FigSemaphoreWaitRelative`). [V-run]" (12, implication 11).** No
  probe or retained output produces it; the same call returned after 10.05 s here (R2).
- **"… until a key frame with a sequence header" (10.2).** No vector shows a recovery: every sample failed in
  every "starting at the 2nd temporal unit" run, including `av1-1-b8-03-sizeup.mkv`, which does contain a second
  sequence header and key frame (`19 samples in: images out 0, error callbacks 19`). The recovery point is
  untested.
- **"The header agrees" (2).** See V.2: the quoted property is about per-frame size changes in formats such as AV1.
- **"There is no 'too many decoders' error to surface" (implication 19).** Shown for 64 sessions in one process on
  this chip. Nothing above 64, across processes, or on another chip was run.
- **"the conversion runs outside this process" (3.4), "slice data is parsed in the helper, not in the caller"
  (11, implication 21).** Supported by where the CPU time goes (software decode: client 1.7–1.9%, helper
  21–33%). Not proven: the image-list check only detects extra bundles, and the client still spends about 0.3 ms
  of CPU per hardware frame in VideoToolbox / CoreMedia code that was not examined. Read both as "the decoders
  run in the helper", not "nothing in the caller reads the sample".
- **"`'&8v0'` / `'&xv0'` (plane 0 `bytesPerRow=61440` …)" (3.1).** 61440 belongs to `'&8v0'`; `'&xv0'` printed
  `bytesPerRow=76800`. **"The software HEVC decoder … out-runs the hardware" (7.2)** holds for the 8-bit
  streams only; Main10 was 1464 fps software against 1974 hardware. **"create a new one (5–30 ms)" (implication
  11)**: 5.3 and 92.8 ms here.

### V.5 Attempts to break claims that failed (the claims stand, now with direct evidence)

- **Shared hardware throughput (8.1).** One feeder thread per session instead of one for all
  (`V/bin/x_extra mt <stream> <n> 2`): H.264 1080p `1 sessions … 1924 fps aggregate`, `4 … 2249`, `16 … 2311`;
  HEVC 1080p 2570 → 2739; H.264 2160p 493 → 638; HEVC 2160p 591 → 735. More sessions add 7–30% and then nothing.
  The single feeder thread was not the limit. [V-run]
- **`DoNotOutputFrame` saves no time (4).** Warm session, key frame timed separately (`x_extra dnof`): non-key
  frames 1.15–1.28 ms flagged against 1.31–2.07 ms normal (H.264 1080p), 3.06–3.34 against 3.18–3.42 (2160p);
  asynchronous 1553–1599 against 1273–1637 fps, 499–500 against 493–500. No gain outside the noise. [V-run]
- **In-band parameter sets are honoured (5.2).** All-plane hash of 8 frames against a native decode of the other
  stream (`x_extra inband`): H.264 `OLD description, no in-band sets: status-0 frames 0/8` and `… + in-band sets
  on the IDR: status-0 frames 8/8 … hash equal …: 8`; HEVC 1/8 and 8/8 with 8 equal. [V-run]
- **Hardware H.264 returns status 0 with wrong pictures when a reference is missing (6).** `x_extra missref`:
  `2(pts 2): st 0 DIFFERENT mad 3.07; … 5(pts 8): st 0 DIFFERENT mad 20.60; …` for all 7 dependent samples;
  identical numbers from the software H.264 decoder; software HEVC the same pattern (mad 0.31–15.00). [V-run]
- **16384x16384 H.264 is really decoded (8.2).** With one luma DC coefficient added to the first macroblock
  (`VTP_DC=1 V/bin/x_p08_dc synth …`), a correct decode gives flat 129 and concealment would give 128:
  `hand-written H.264 16384x16384 … require hardware create 0, usingHW=yes; frames ok 3/3; output 16384x16384
  '420v' mean luma 129.0`, and 129.0 from the software decoder and at 64x64, 1080p and 4096x4096. [V-run]
- **The streams contain B-frames; the HEVC stream is open-GOP.** `python3 -I V/src/slices.py` on the `.vts`
  files: `h264_1080_b.vts … 0:pts0:IDR-IK 1:pts4:P 2:pts2:B 3:pts1:B 4:pts3:B …`;
  `hevc_1080_b.vts … 57:pts60:CRA:IK 58:pts58:RASL_R:B 59:pts57:RASL_N:B 60:pts59:RASL_N:B`. The three `-17694`
  drops of section 6 are exactly the RASL pictures. [V-run]
- **Back pressure (1.3).** With the first callback held (`x_extra bp`), `async DecodeFrame calls that returned
  = 4 of 40` (H.264 1080p, 2160p, HEVC 2160p, Main10), 2–3 (HEVC 1080p), 1–2 (H.264 360p), 0 (software H.264), 7
  (software HEVC). "At most 4" is right; the call can block with fewer outstanding. [V-run]
- **`Invalidate` on a healthy session delivers every in-flight frame (4)**, also for the software decoders
  (`x_more inv … sw`: HEVC `callbacks before Invalidate 33, when it returned (3.12 ms) 40`). [V-run]
- **The helper outlives the session (implication 18).** `x_more warm <stream> 70`: `after 70 s idle with no
  session the helper is still running; second create 5.1 ms`. Warming up at host start is good for at least
  70 s; longer was not tried. [V-run]

### V.6 New observations that bear on the design

- **VP9: the description's dimensions must equal the key frame's exactly.** `VTP_W=… VTP_H=… V/bin/x_p10_dims
  …/vp90-2-00-quantizer-00.webm` with 1920x1080, 704x576, 368x304, 352x290, 320x240 and 176x144 for a 352x288
  stream: every run `2 samples in: images out 0, error callbacks 2 (first -12909)`. Section 2's "wrong
  dimensions do not fail" is an H.264/HEVC result only. The VP9 resize and SVC failures are consistent with
  this rule; they still fail with larger descriptions. [V-run]
- **AV1: the 4-byte `av1C` and the full one are not equivalent when the declared size is wrong.** 352x288
  stream, description 176x144: full `av1C` → `images out 2 … output '420v' 352x288`; 4-byte `av1C` → `images
  out 0, error callbacks 2 (first -12909)`. Description 1920x1080: full → buffers 1920x1080; 4-byte → buffers
  352x288 with `displaySize 512x288`. Appending the sequence header makes the session independent of a too-small
  `codedWidth`/`codedHeight`. [V-run]
- **Row stride is not the width in general.** `V/bin/x_geom`: 854x480 → `plane0 854x480 bpr=896 … ext(l,r,t,b)=
  0,10,0,0`; 1366x768 → `bpr=1408`; 1000x562 → `bpr=1024 … ext=0,8,0,14` (H.264 and HEVC hardware). Software
  HEVC 1920x1080 → `bpr=2176 … ext(l,r,t,b)=71,71,71,79`, so the luma plane does not start at the allocation and
  Y and UV are not contiguous. This answers "Still open" 5 for stride and supports implication 8. [V-run]
- **One list serves every bit depth and range.** Attributes `['420v','420f','x420','xf20']` + IOSurface + Metal
  gave `'420v'` (8-bit video range), `'420f'` (8-bit full range) and `'x420'` (Main10), each with
  `shared=true info=0x0`. `MetalCompatibility` is harmless when a format list is present. A list that does not
  contain the native format converts silently (`['420v','420f']` on Main10 → `'420v' shared=false info=0x4`;
  `'420v'` alone on a full-range stream → `shared=false`). The host need not know the bit depth before creating
  the session. [V-run]

### V.7 The implications against the evidence

| # | Verdict |
|---|---|
| 1 | Solid for H.264, HEVC, AV1 and VP9 on this machine. "Bit-identical" is shown for the luma of frame 0 (and, for the in-band case, all planes of 8 frames). |
| 2 | Solid for H.264/HEVC (crop / pad / `-6661`). `-6661` is documented (R8). For VP9 and AV1 the report had no evidence; V.6 supplies it and it is stricter: VP9 fails on any mismatch, AV1 depends on whether `av1C` carries the sequence header. |
| 3 | Solid on where the tags come from. The reading of `ColorInfoGuessedBy` is wrong as worded (R9). "Range is reliable" holds at session creation only (R7). |
| 4 | Solid: 16 combinations, timestamps compared, B-frames confirmed in the bitstream. Depth 2 is a property of these streams. |
| 5 | Mostly solid. "Never on the caller" and the counting sentence are refuted (R3, R4). The 4-frame window is an upper bound. |
| 6 | Solid for a healthy session, hardware and software. On a session whose helper died, `Invalidate` drops the outstanding frames (FrameDropped) and takes 10 s (R2). |
| 7 | Solid, and can be simplified: one four-format list (V.6). `'p420'` is not a public format name. BGRA cost reproduced at 1080p (+0.26–0.32 ms) and measured at 2160p (+0.44–0.48 ms). |
| 8 | Solid for 1080 → 1080 with 8 hidden rows. "Stride was the row size" is specific to widths that are multiples of 64 (V.6). |
| 9 | Solid up to the 240 frames tried. |
| 10 | Solid as a table of what was seen. "Only `-12916` and `-12903` come from the call" is "in these probes". Add `-17696` + FrameDropped (R2) and "status 0 with wrong output for a description mismatch" (R7). |
| 11 | The need for a watchdog is solid. The mechanism is not as described: calls time out after about 10 s, dropped frames are called back, the session object recovers by itself, and disposal (`Invalidate` or `CFRelease`) blocks 10 s but returns (R2). A new session (5–93 ms) is still far faster than waiting. |
| 12 | Solid except the 64x64 figure (R6). |
| 13 | Solid for "`Enable = false` gives `-12906` for VP9 and AV1 here". |
| 14 | Solid when the declared size is right; see V.6 for when it is not. |
| 15 | Solid. |
| 16 | Solid and pixel-checked (V.5), with one more trap: an in-band range change is ignored (R7). |
| 17 | Refuted for AV1 as a necessity (R5); solid for H.264, HEVC and VP9. Cost figures: 5–11 ms at 1080p here (R1). |
| 18 | Solid: 54–78 ms first create in every run here; the helper stays at least 70 s (V.5). |
| 19 | The shared-throughput finding is solid and survived a multi-threaded test (V.5). "35 / 9 streams" is a ceiling (V.4). "No error to surface" is unsupported beyond 64 sessions in one process. 16384x16384 is a real decode (V.5). |
| 20 | Numbers reproduced (4.3–5.1% paced; copy +0.3 to +1.5 points). The attribution of the remaining cost is [I], as the report says. |
| 21 | Solid as "the decoders run in a per-process helper". "Nothing is parsed in the caller" is not established (V.4). |
| 22 | Solid; the `DoNotOutputFrame` timing is now measured without the key frame (V.5). |

### V.8 What this pass did not check

`p07 props` values beyond those quoted; whether film grain is applied; anything in "Not testable here"; pixel
correctness of the H.264 frames decoded after the session recovers in R2; helper lifetime beyond 70 s; the paced
multi-session test on an idle machine; HEVC or 10-bit in the multi-session tests; the VP9/AV1 vectors' provenance
(the files on disk were used as found).
