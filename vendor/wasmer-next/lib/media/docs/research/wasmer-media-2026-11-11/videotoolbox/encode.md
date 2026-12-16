# VTCompressionSession: experiments on this machine

Research date: 2026-11-11. Second pass over the encoder half of
`docs/research/wasmer-media-2026-11-11/apple.md` (section 3),
replacing inference with probes.

## 0. Method, tags, commands

**Machine.** macOS 27.0 (build 26A428), Apple M5 Max (18 cores), Apple clang 21.0.0, SDK
`/Library/Developer/CommandLineTools/SDKs/MacOSX27.0.sdk`. Every `[V-run]` claim holds for this OS
and this chip only.

**Tags.**
- `[V-run]` observed in a probe on this machine; the probe and the output lines are given.
- `[V-hdr]` read in an SDK header, cited as `file:line`. `VTCP.h` = `VTCompressionProperties.h`,
  `VTCS.h` = `VTCompressionSession.h`, both in
  `/Library/Developer/CommandLineTools/SDKs/MacOSX27.0.sdk/System/Library/Frameworks/VideoToolbox.framework/Headers/`;
  `VTErrors.h`, `VTSession.h`, `VTVideoEncoderList.h` are in the same directory; `CMSampleBuffer.h`
  and `CMFormatDescription.h` are in `.../CoreMedia.framework/Headers/`.
- `[I]` inferred or from memory.

**Probes.** Sources (Objective-C, no ARC, system frameworks only) are in
`docs/research/wasmer-media-2026-11-11/videotoolbox/probes/encode/`:

| File | Purpose |
|---|---|
| `vtcommon.h` | shared helpers: synthetic frames, session open, output collector, CPU accounting |
| `spsparse.h` | small H.264 / HEVC SPS reader (reaches the VUI) |
| `p1_inventory.m` | encoder list, supported-property dictionaries, create attempts |
| `p2_output.m` | format description, parameter sets, per-sample timestamps / attachments / NAL units (four ordinary encoders with reordering, both hardware encoders without, both low-latency encoders) |
| `p3_config.m` | every `VideoEncoderConfig` field against six encoder selections |
| `p4_input.m` | native pixel formats, session pool, cost of BGRA / P010 / non-IOSurface input |
| `p5_backpressure.m` | latency, `CompleteFrames`, burst, overload, callback thread |
| `p6_throughput.m` | frames per second and CPU |
| `p7_limits.m` | concurrent sessions, frame sizes, status codes |
| `p8_roundtrip.m` | encode, reduce to bytes, decode with `VTDecompressionSession`, PSNR, colour |
| `build.sh` | builds probes into a directory outside the repository |

Build (all probes) and the run commands used. `P` is the probes directory above, `O` is
`$SCRATCH/vt/encode`
(binaries and the full `*.out` files are there):

```
$P/build.sh $O        # = /usr/bin/clang -O2 -fno-objc-arc -Wall -Wno-unused-function -o $O/NAME $P/NAME.m \
                      #     -framework Foundation -framework VideoToolbox -framework CoreMedia -framework CoreVideo \
                      #     -framework CoreFoundation -framework IOSurface
$O/p1_inventory full
$O/p2_output
$O/p3_config bitrate cbr vbr ; $O/p3_config quantizer svc keyframe ; $O/p3_config realtime misc ; $O/p3_config midsession alpha misc
$O/p4_input attrs ; $O/p4_input cost 0 2 ; $O/p4_input cost 3 4 ; $O/p4_input cost 5 6     # outputs p4_attrs.out, p4_cost_a.out, p4_cost_b.out, p4_cost_c.out
$O/p5_backpressure latency ; ... complete ; ... thread ; ... burst ; ... overload ; ... flushrace ; ... flushrace 120 0 ; ... flushrace 120 2
$O/p6_throughput 1920 1080 30 6000000 ; $O/p6_throughput 1920 1080 60 9000000 ; $O/p6_throughput 3840 2160 30 20000000
$O/p7_limits sessions ; $O/p7_limits sizes ; $O/p7_limits errors
$O/p8_roundtrip
```

Every invocation finished in under two minutes (longest: `p4_input cost 0 2`, 63 s; `p5_backpressure flushrace`, 73 s).

**The six encoder selections** used as columns everywhere:

| Name | Codec | `encoderSpecification` | Encoder ID that was selected `[V-run]` |
|---|---|---|---|
| h264-hw | `avc1` | `RequireHardwareAcceleratedVideoEncoder = true` | `com.apple.videotoolbox.videoencoder.ave.avc` |
| h264-sw | `avc1` | `EnableHardwareAcceleratedVideoEncoder = false` | `com.apple.videotoolbox.videoencoder.h264` |
| hevc-hw | `hvc1` | Require = true | `com.apple.videotoolbox.videoencoder.ave.hevc` |
| hevc-sw | `hvc1` | Enable = false | `com.apple.videotoolbox.videoencoder.hevc.vcp` |
| h264-ll | `avc1` | `EnableLowLatencyRateControl = true` | `com.apple.videotoolbox.videoencoder.h264.rtvc` |
| hevc-ll | `hvc1` | `EnableLowLatencyRateControl = true` | `com.apple.videotoolbox.videoencoder.hevc.rtvc` |

**Test content.** Synthetic NV12 frames (moving gradient, moving 64x64 box, static texture); rate tests
add +-10 per-frame luma noise and never repeat a frame. Real camera or screen content was not used, so
absolute bitrates and PSNR values are not representative; comparisons between settings are.

**Conditions that limit the measurements.**
- Other work was running on the machine the whole time (load average 7 to 41; an unrelated
  process used about 15 cores for part of the session). Hardware-encoder numbers repeated within a
  few percent across runs; [UNSUPPORTED, see Verification] software-encoder numbers moved by up to 2x (section 6).
- CPU time of the hardware media engine and of kernel threads is not visible to an unprivileged
  process and is not in any CPU figure below.
- Not tested at all: sleep/wake, display or GPU changes, low-power mode, thermal throttling, a second
  process competing for the encoder, any other Mac, iOS.

## 1. Encoder inventory

Probe: `p1_inventory.m`.

### 1.1 The list

`VTCopyVideoEncoderList(NULL, &list)` returned 27 entries. `[V-run]`

```
VTCopyVideoEncoderList -> noErr, 27 entries
ENC codec=avc1 hw=YES id=com.apple.videotoolbox.videoencoder.ave.avc      name="Apple H.264 (HW)" codecName="H.264" instLimit=- reorder=- perf=400 qual=- gpu=-
ENC codec=avc1 hw=no  id=com.apple.videotoolbox.videoencoder.h264         name="Apple H.264 (SW)" codecName="H.264" instLimit=- reorder=- perf=200 qual=- gpu=-
ENC codec=hvc1 hw=YES id=com.apple.videotoolbox.videoencoder.ave.hevc     name="Apple HEVC (HW)" codecName="HEVC" instLimit=- reorder=- perf=400 qual=90 gpu=-
ENC codec=hvc1 hw=no  id=com.apple.videotoolbox.videoencoder.hevc.vcp     name="Apple HEVC (SW)" codecName="HEVC" instLimit=- reorder=- perf=0 qual=100 gpu=-
ENC codec=muxa hw=YES id=com.apple.videotoolbox.videoencoder.hevc-with-alpha:com.apple.videotoolbox.videoencoder.ave.hevc name="Apple Muxed Alpha-Apple HEVC (HW)" ...
ENC codec=muxa hw=no  id=com.apple.videotoolbox.videoencoder.hevc-with-alpha:com.apple.videotoolbox.videoencoder.hevc.vcp name="Apple Muxed Alpha-Apple HEVC (SW)" ...
LISTED av01=0 vp09=0 vp08=0
```

The other 21 entries: ProRes 422 Proxy / LT / 422 / HQ / 4444 / 4444 XQ (one software and one hardware
encoder each), JPEG (software and hardware), H.263 (software), depth-HEVC and disparity-HEVC
(hardware and software each), and uncompressed `24 ` / `32 ` RGB. `[V-run]`

- No entry carries `kVTVideoEncoderList_InstanceLimit` ("there is a global instance limit cap on this
  encoder", `[V-hdr]` `VTVideoEncoderList.h:48`). `[V-run]` (`instLimit=-` on all 27 lines)
- The two low-latency encoders (`...h264.rtvc`, `...hevc.rtvc`) are **not in the list**; they only
  appear as the `EncoderID` of a session created with the low-latency key. `[V-run]`

### 1.2 AV1, VP9, VP8

```
CREATE av01 default                 codec=av01 -> kVTCouldNotFindVideoEncoderErr
CREATE av01 require-hw              codec=av01 -> kVTCouldNotFindVideoEncoderErr
CREATE av01 sw-only                 codec=av01 -> kVTCouldNotFindVideoEncoderErr
CREATE vp09 default                 codec=vp09 -> kVTCouldNotFindVideoEncoderErr
CREATE vp08 default                 codec=vp08 -> kVTCouldNotFindVideoEncoderErr
== SUPPORTED av01 1920x1080 codec=av01 -> kVTCouldNotFindVideoEncoderErr encoderID=- nprops=0
```

`VTCompressionSessionCreate` for `av01`, `vp09`, `vp08` fails with -12908, with and without the
hardware keys. `[V-run]` `/System/Library/Video/Plug-Ins/AV1EncoderSW.bundle` exists on disk `[V-run]`
(`ls`), but no public call reaches it. [REFUTED, see Verification] This **confirms** apple.md section 3.

### 1.3 Which keys each encoder supports

`VTCopySupportedPropertyDictionaryForEncoder(1920, 1080, codec, spec, &id, &props)` (`[V-hdr]`
`VTVideoEncoderList.h:60-66`) returned 140 properties for h264-hw, 71 for h264-sw, 169 for hevc-hw,
91 for hevc-sw, 114 for each low-latency encoder. `[V-run]` Presence of the keys that matter (Y = key
present in the dictionary), then confirmed by actually setting them on a session (section 3):

| Key | h264-hw | h264-sw | hevc-hw | hevc-sw | h264-ll | hevc-ll |
|---|---|---|---|---|---|---|
| `AverageBitRate` | Y | Y | Y | Y | Y | Y |
| `DataRateLimits` | Y | Y | Y | n | Y | Y |
| `ConstantBitRate` | Y | n | Y | n | n | n |
| `VariableBitRate`, `VBVMaxBitRate`, `VBVBufferDuration` | Y | n | Y | n | n | n |
| `Quality` | Y | n | Y | Y | n | n |
| `ConstantQualityFactor` (macOS 27) | Y | n | Y | n | n | n |
| `SupportsBaseFrameQP` | n | n | n | n | Y | Y |
| `MaxAllowedFrameQP`, `MinAllowedFrameQP` | Y | n | Y | n | Y | Y |
| `RealTime`, `ExpectedFrameRate`, `AllowFrameReordering`, `AllowTemporalCompression`, `MaxKeyFrameInterval`, `MaxKeyFrameIntervalDuration`, `MaximizePowerEfficiency`, `ProfileLevel` | Y | Y | Y | Y | Y | Y |
| `MaximumRealTimeFrameRate`, `PrioritizeEncodingSpeedOverQuality`, `AllowOpenGOP` | Y | n | Y | n | n | n |
| `MaxFrameDelayCount` | Y, **read-only** | n | Y, **read-only** | n | n | n |
| `BaseLayerFrameRateFraction`, `BaseLayerBitRateFraction` | n | n | n | n | Y | Y |
| `BaseLayerFrameRate` | n | n | Y | n | n | n |
| `EnableLTR`, `ReferenceBufferCount` | n | n | n | n | Y | Y |
| `H264EntropyMode` | Y | Y | n | n | Y | Y |
| `OutputBitDepth` | n | n | Y | n | n | n |
| `ColorPrimaries`, `TransferFunction`, `YCbCrMatrix`, `MasteringDisplayColorVolume`, `ContentLightLevelInfo`, `HDRMetadataInsertionMode`, `PreserveDynamicHDRMetadata` | Y | Y | Y | Y | Y | Y |
| `AlphaChannelMode` | n | n | n | n | Y | Y |
| `MultiPassStorage` | Y | Y | Y | n | n | n |
| `SupportedPresetDictionaries`, `CalculateMeanSquaredError` | Y | n | Y | n | Y | Y |
| `MaxH264SliceBytes` | n | n | n | n | n | n |
| `UsingHardwareAcceleratedVideoEncoder` | Y | n | Y | n | **n** | **n** |
| `NumberOfPendingFrames`, `PixelBufferPoolIsShared`, `VideoEncoderPixelBufferAttributes`, `EncoderID` | Y | Y | Y | Y | Y | Y |

`[V-run]` (the `-- MATRIX` lines of `p1_inventory`; the read-only status is the line
`MaxFrameDelayCount [ReadOnly] type=Number` in the full dump). The `muxa` encoders add
`AlphaChannelMode` and `TargetQualityForAlpha` to the hevc-hw / hevc-sw columns. `[V-run]`

Value lists the dictionaries report: `[V-run]`
- h264-hw `ProfileLevel`: 35 values (Baseline, Main, High at fixed levels and AutoLevel, plus the constrained variants).
- hevc-hw `ProfileLevel`: `HEVC_Main_AutoLevel, HEVC_Main10_AutoLevel, HEVC_Main444_AutoLevel, HEVC_Main44410_AutoLevel, HEVC_Main42210_AutoLevel, HEVC_Monochrome_AutoLevel, HEVC_Monochrome10_AutoLevel, HEVC_MainStill_AutoLevel`.
- hevc-sw `ProfileLevel`: Main10, Main, MainStill, Monochrome, Monochrome10 (AutoLevel only).
- `ColorPrimaries`: `ITU_R_709_2, EBU_3213, SMPTE_C, ITU_R_2020, P3_D65, DCI_P3`; `TransferFunction`: `ITU_R_709_2, SMPTE_240M_1995, Linear, IEC_sRGB, ITU_R_2020, SMPTE_ST_2084_PQ, SMPTE_ST_428_1, ITU_R_2100_HLG, UseGamma`; `YCbCrMatrix`: `Identity, ITU_R_709_2, ITU_R_601_4, SMPTE_240M_1995, ITU_R_2020, ITU_R_2100_ICtCp`.

The dictionaries also list many keys that are in no public header (for example `NumberOfTemporalLayers`,
`InputQueueMaxCount`, `StrictKeyFrameInterval`, `EnableFrameDropping`, `NumberOfSlices`). `[V-run]`
They are private; this report does not propose using any of them.

Defaults read from a fresh 1280x720 session: `[V-run]`

```
defaults h264-hw : RealTime=NULL AllowFrameReordering=1 MaxFrameDelayCount=3 ProfileLevel= MaxKeyFrameInterval=0 MaxKeyFrameIntervalDuration=-1 AverageBitRate=6220800 ExpectedFrameRate=30 AllowOpenGOP=0 H264EntropyMode=CABAC PrioritizeEncodingSpeedOverQuality=0 UsingHardwareAcceleratedVideoEncoder=1 ...
defaults hevc-hw : RealTime=NULL AllowFrameReordering=1 MaxFrameDelayCount=3 ProfileLevel= MaxKeyFrameInterval=0 MaxKeyFrameIntervalDuration=-1 AverageBitRate=3110400 ExpectedFrameRate=30 AllowOpenGOP=1 ... NumberOfTemporalLayers=1 ...
defaults h264-ll : RealTime=NULL AllowFrameReordering=0 MaxFrameDelayCount=(unsupported) ProfileLevel=H264_High_AutoLevel ... AverageBitRate=645120 ExpectedFrameRate=30 ... UsingHardwareAcceleratedVideoEncoder=(unsupported) BaseLayerFrameRateFraction=-1 SupportsBaseFrameQP=1 ...
```

Two defaults to note: frame reordering is **on** for the four ordinary encoders, and the low-latency
encoders start at 645 kbit/s whatever the frame size (they then drop frames at 1080p until a bitrate
is set; seen in `p7_limits`, first version).

## 2. Output format: the encoded chunk and the decoder configuration

Probe: `p2_output.m` (640x360, 16 frames, `MaxKeyFrameInterval = 12`, 1 Mbit/s; eight runs), plus
`p8_roundtrip.m` for the SPS contents.

### 2.1 Where the parameter sets are

- Only in the `CMFormatDescription` of the output sample buffers; never in the sample data. `[V-run]`
  H.264 key samples hold NAL types 6 (SEI) and 5 (IDR); HEVC key samples hold 39 (prefix SEI) and
  19/20/21; no type 7/8 or 32/33/34 appears in any sample:

```
(h264-hw) OUT[ 0] src= 0 pts=0.0000 dts=0.0000 dur=0.0333 bytes=  2423 NotSync=-1 DependsOnOthers=0 IsDependedOnByOthers=-1 PartialSync=-1 tl=-1 nsamples=1 contiguous=1 nals(len4 tiles-exactly)=[6/ref0(54),5/ref1(2361)]
(hevc-hw) OUT[ 0] src= 0 pts=0.0000 dts=0.0000 dur=0.0333 bytes=  5244 NotSync=-1 DependsOnOthers=0 IsDependedOnByOthers=-1 PartialSync=-1 tl=-1 nsamples=1 contiguous=1 nals(len4 tiles-exactly)=[39/tid0(59),20/tid0(5177)]
(hevc-sw) OUT[ 0] src= 0 pts=0.0000 dts=0.0000 dur=0.0333 bytes= 14114 NotSync=0 DependsOnOthers=0 IsDependedOnByOthers=-1 PartialSync=-1 tl=-1 nsamples=1 contiguous=1 nals(len4 tiles-exactly)=[19/tid0(14110)]
(h264-ll) OUT[ 0] src= 0 pts=0.0000 dts=0.0000 dur=0.0333 bytes=  2626 NotSync=-1 DependsOnOthers=0 IsDependedOnByOthers=1 PartialSync=-1 tl=-1 nsamples=1 contiguous=1 nals(len4 tiles-exactly)=[5/ref1(2622)]
```

(In these lines -1 means "attachment absent", 0 "present and false", 1 "present and true"; `ref` is
`nal_ref_idc`, `tid` the HEVC temporal id; the leading label in parentheses is added here.)

- The format description already contains a ready-made ISO-BMFF configuration record under
  `kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms` (`[V-hdr]`
  `CMFormatDescription.h:260`): key `avcC` or `hvcC`. `[V-run]`

```
FMT ext atoms[avcC] = 35 bytes: 0164001effe100102764001eac5650280bfe59a80808081001000428ee3cb0fdf8f800
FMT avcC: version=1 profile=100 compat=0x00 level=30 lengthSizeMinusOne=3 numSPS=1
PSETS getter -> noErr count=2 NALUnitHeaderLength=4
PSET[0] nal_type=7 size=16 bytes=2764001eac5650280bfe59a808080810
PSET[1] nal_type=8 size=4 bytes=28ee3cb0
FMT ext atoms[hvcC] = 104 bytes: 010160000000b000000000003ff000fcfdf8f800000b03a00001001840010c01ffff0160...
FMT hvcC: version=1 ... lengthSizeMinusOne=3 numArrays=3
PSETS getter -> noErr count=3 NALUnitHeaderLength=4       (VPS 32, SPS 33, PPS 34)
```

  The same sets come out of `CMVideoFormatDescriptionGetH264ParameterSetAtIndex` /
  `...GetHEVCParameterSetAtIndex` (`[V-hdr]` `CMFormatDescription.h:1296, 1320`), and the SPS bytes
  inside `avcC` are the bytes the getter returns (compare the two hex strings above). `[V-run]`
- The HEVC software encoder and both `muxa` encoders put **SEI NAL units inside the record** as well
  (NAL types in the record: `32 33 34 39 39` for hevc-sw with HDR metadata, `32 33 33 34 34 39` for
  `muxa`). `[V-run]` (`p8_roundtrip`, lines "NAL types inside the description record")
- The format description object did not change during a session, including across a mid-session
  bitrate change (`formatDescriptionPointerChanges=0`, `formatDescChanged=0`). `[V-run]`

### 2.2 Sample data

- One sample per `CMSampleBuffer`, one contiguous `CMBlockBuffer` (`nsamples=1 contiguous=1` on every
  line). `[V-run]`
- Length-prefixed NAL units with a **4-byte** big-endian length on all six encoders; the lengths tile
  the buffer exactly (`nals(len4 tiles-exactly)`), and both `avcC` and `hvcC` say
  `lengthSizeMinusOne=3`. `[V-run]` No Annex B start codes, no access unit delimiter.
- H.264 hardware: one slice per frame. H.264 software: 5 slices per frame at 640x360 plus an SEI in
  every sample. `[V-run]`

### 2.3 Key, droppable and layer marking

Sample attachments (`CMSampleBufferGetSampleAttachmentsArray`, index 0): `[V-run]`

| Frame | `NotSync` | `DependsOnOthers` | `IsDependedOnByOthers` | Other |
|---|---|---|---|---|
| key (hardware, H.264 software) | **absent** | false | absent | HEVC hardware: `HEVCSyncSampleNALUnitType` = 20 or 21 |
| key (HEVC software) | **present, false** | false | absent | |
| key (low-latency) | absent | false | **true** | plus undocumented keys, below |
| referenced inter frame (ordinary encoders) | true | true | absent | |
| referenced inter frame (low-latency) | true | true | true | |
| non-referenced inter frame (B, droppable P, enhancement layer) | true | true | **false** | |

```
(h264-hw key)   sample attachments: { DependsOnOthers = 0; }
(hevc-hw key)   sample attachments: { DependsOnOthers = 0; HEVCSyncSampleNALUnitType = 20; }
(inter)         sample attachments: { DependsOnOthers = 1; NotSync = 1; }
(h264-hw B)     OUT[ 3] src= 1 pts=0.0333 dts=0.1000 dur=0.0333 bytes=  1339 NotSync=1 DependsOnOthers=1 IsDependedOnByOthers=0 PartialSync=-1 tl=-1 nsamples=1 contiguous=1 nals(len4 tiles-exactly)=[1/ref0(1335)]
(h264-ll key)   sample attachments: { DependsOnOthers = 0; EarlierDisplayTimesAllowed = 0; EncodedFrameAvgQP = 27; FECGroupID = 0; FECLastFrameInGroup = 1; FECLevelOfProtection = 3; IsDependedOnByOthers = 1; RequireLTRAcknowledgementToken = 0; TemporalID = 0; }
(hevc-ll inter) sample attachments: { DependsOnOthers = 1; EarlierDisplayTimesAllowed = 0; EncodedFrameAvgQP = 19; IsDependedOnByOthers = 1; NotSync = 1; TemporalID = 0; }
```

- The low-latency encoders attach more than the documented keys: `TemporalID`, `EncodedFrameAvgQP`,
  `FEC...`, and `RequireLTRAcknowledgementToken` (the last is public, `[V-hdr]` `VTCP.h:1302`, and
  appeared although `EnableLTR` was not set). `TemporalID` and `EncodedFrameAvgQP` are in no public
  header. `[V-run]`

- So "key" must be computed as *`NotSync` absent or false* (the header says "absence of this key
  implies Sync", `[V-hdr]` `CMSampleBuffer.h:1504`); testing for `NotSync == false` alone misses every
  hardware key frame, testing for absence alone misses HEVC software key frames. `[V-run]`
- `IsDependedOnByOthers == false` matched `nal_ref_idc == 0` on every H.264 frame checked, and it is
  the only marker of the enhancement temporal layer on H.264. `[V-run]` On HEVC the temporal id is also
  in the NAL header, and hevc-hw with `BaseLayerFrameRate` additionally attaches
  `kCMSampleAttachmentKey_HEVCTemporalLevelInfo` (`[V-hdr]` `CMSampleBuffer.h:1551`). `[V-run]` (3.6)
- No attachments on the buffer itself (`buffer attachments: (none)`). `[V-run]`

### 2.4 Order and timestamps

- The callback runs in decode order (`[V-hdr]` `VTCS.h:63-64`). With `AllowFrameReordering = true`
  the four ordinary encoders reorder: `[V-run]`

  | Encoder | `src=` column of the 16 `OUT[..]` lines, in output order |
  |---|---|
  | h264-hw | 0 4 2 1 3 8 6 5 7 10 9 11 12 13 14 15 |
  | hevc-hw | 0 4 2 1 3 8 6 5 7 12 10 9 11 15 14 13 |
  | h264-sw | 0 2 1 4 3 6 5 8 7 10 9 11 12 14 13 15 |

- Decode timestamps are **not always there**. On the hardware encoders with reordering off,
  `CMSampleBufferGetDecodeTimeStamp` is `kCMTimeInvalid` (`dts=INVALID` on every line of the two
  `reorder=0` hardware runs; `SUMMARY ... dts_all_valid=0`). With reordering on (all four ordinary
  encoders) and on the low-latency encoders it is valid; on the low-latency encoders it equals the
  PTS. `[V-run]` The software encoders with reordering off were not looked at for this.
- When present, the DTS starts at the first PTS and increases by one frame duration per output; it is
  **not shifted**, so reordered frames have PTS < DTS (`src= 1 pts=0.0333 dts=0.1000`). `[V-run]` A
  muxer needs its own composition offset; a WebCodecs-style chunk only carries the PTS anyway.
- `sourceFrameRefcon` comes back with each output and identified the source frame correctly in every
  run. `[V-run]`
- HEVC hardware with reordering emits **open-GOP** key frames by default: the periodic key frame is a
  CRA (NAL type 21) that is output before earlier-PTS RASL frames (types 8/9) which need the previous
  GOP. It is still marked as a sync sample. `[V-run]`

```
OUT[ 9] src=12 pts=0.4000 dts=0.3000 dur=0.0333 bytes=  8616 NotSync=-1 DependsOnOthers=0 IsDependedOnByOthers=-1 ... nals(len4 tiles-exactly)=[39/tid0(27),21/tid0(8581)]
OUT[10] src=10 pts=0.3333 dts=0.3333 dur=0.0333 bytes=   658 NotSync=1 DependsOnOthers=1 IsDependedOnByOthers=-1 ... nals(len4 tiles-exactly)=[9/tid0(654)]
OUT[11] src= 9 pts=0.3000 dts=0.3667 dur=0.0333 bytes=   870 NotSync=1 DependsOnOthers=1 IsDependedOnByOthers=0 ... nals(len4 tiles-exactly)=[8/tid0(866)]
opengop hevc-hw  AllowOpenGOP=default: IDR_W_RADL=0 IDR_N_LP=1 CRA=2 RASL=6 RADL=0 keys at src=[0,12,24] ...
opengop hevc-hw  AllowOpenGOP=false: IDR_W_RADL=0 IDR_N_LP=4 CRA=0 RASL=0 RADL=0 keys at src=[0,9,18,27] ...
```

  `kVTCompressionPropertyKey_AllowOpenGOP = false` removes them (`[V-hdr]` `VTCP.h:191-198`; default
  read back as 1 on hevc-hw, 0 on h264-hw). `[V-run]` Side effect seen: the key interval became 9
  instead of the requested 12. H.264 (both) and HEVC software produced only IDR key frames. `[V-run]`

### 2.5 What the bitstream itself says (SPS)

Parsed with `spsparse.h` in `p8_roundtrip`: `[V-run]`

```
(h264-hw, colour set as session properties)  bitstream SPS: profile_idc=100 level_idc=31 1280x720 bitDepth=8 vui=1 video_signal_type=1 full_range=0 colour_description=1 (primaries=1 transfer=1 matrix=1) timing_info=0 bitstream_restriction=0
(h264-ll)                                    bitstream SPS: ... vui=1 ... timing_info=0 bitstream_restriction=1 (max_num_reorder_frames=0 max_dec_frame_buffering=5)
(h264-hw, nothing set)                       bitstream SPS: profile_idc=100 level_idc=31 1280x720 bitDepth=8 vui=0
(h264-sw, nothing set)                       bitstream SPS: ... vui=1 video_signal_type=1 full_range=0 colour_description=1 (primaries=2 transfer=2 matrix=2) timing_info=0 bitstream_restriction=0
(hevc-hw Main10, BT.2020 PQ)                 bitstream SPS: profile_idc=2 level_idc=93 1280x720 bitDepth=10 vui=1 video_signal_type=1 full_range=0 colour_description=1 (primaries=9 transfer=16 matrix=9) timing_info=0 max_sub_layers=1 sps_max_num_reorder_pics=2 sps_max_dec_pic_buffering=5
(h264-hw, 420f source)                       bitstream SPS: ... full_range=1 colour_description=1 (primaries=1 transfer=1 matrix=1) ...
```

- Colour and range reach the VUI **only when set as session properties** (`ColorPrimaries`,
  `TransferFunction`, `YCbCrMatrix`); the range follows the source pixel format (`420f` gives
  `full_range=1`). `[V-run]`
- Colour attachments on the *source pixel buffers* (set with `CVBufferSetAttachment`, propagate mode)
  were ignored by both hardware encoders: no VUI, no colour extension on the format description.
  `[V-run]` (cases "colour only as attachments on the source buffers": `primaries=- transfer=- matrix=-`,
  `vui=0`)
- No encoder wrote `timing_info`. Only the low-latency H.264 encoder wrote `bitstream_restriction`
  (`max_num_reorder_frames=0`). `[V-run]` A decoder therefore cannot learn "no reordering" from an
  ordinary h264-hw stream encoded with `AllowFrameReordering = false`.
- HDR static metadata (`MasteringDisplayColorVolume`, `ContentLightLevelInfo` set as session
  properties): the **hardware** HEVC encoder put it only in the format description extensions, not in
  the `hvcC` record and not in SEI; the **software** HEVC encoder put SEI 137 and 144 both in the
  record and in the first chunk. `[V-run]`

```
(hevc-hw Main10) SEI payload types in the first chunk: [5(50 bytes) 1148(0 bytes) ] ; NAL types inside the description record: [32 33 34 ]
(hevc-sw Main10) SEI payload types in the first chunk: [137(24 bytes) 144(4 bytes) ] ; NAL types inside the description record: [32 33 34 39 39 ]
```

  (`1148(0 bytes)` is the probe's SEI walker running past the end of the first message; only type 5,
  user data unregistered, is really there.)

### 2.6 The records this defines

- **Encoded chunk**: `{ bytes (4-byte length-prefixed NAL units, parameter sets excluded), timestamp = PTS, duration, key = NotSync absent or false, droppable = (IsDependedOnByOthers == false), temporal layer id }`.
  The output sequence is decode order. No DTS is needed in the record. `[V-run]` for each field's source.
- **Decoder configuration** (the `decoderConfig` of the first output and of any later change):
  `description` = the `avcC` / `hvcC` atom payload taken verbatim from the format description;
  `codedWidth/Height` from the format description (hardware rounds odd sizes down, 7.2);
  `colorSpace` = primaries / transfer / matrix / full range taken from the format description
  extensions (present only if the host set them, 2.5); HDR blobs from the extensions; an alpha flag
  from `kCMFormatDescriptionExtension_ContainsAlphaChannel`. `[V-run]`

## 3. `VideoEncoderConfig` fields against reality

Probe: `p3_config.m`, 1280x720 unless noted. "set" = result of `VTSessionSetProperty` on a fresh session.

| WebCodecs field | VT key | h264-hw | h264-sw | hevc-hw | hevc-sw | h264-ll | hevc-ll | Observed `[V-run]` |
|---|---|---|---|---|---|---|---|---|
| `bitrate` | `AverageBitRate` | works | works | works | works (overshoots) | works | works | 3.1 |
| `bitrateMode: "constant"` | `ConstantBitRate` | **works** | NotSupported | **works** | NotSupported | NotSupported | NotSupported | pads with filler NALs, 3.2 |
| `bitrateMode: "variable"` | `AverageBitRate` (+ `DataRateLimits`) | works, cap honoured | set ok, cap not honoured | works, cap honoured | cap NotSupported | set ok, cap not honoured | set ok, cap not honoured | 3.2 |
| same, macOS 26 keys | `VariableBitRate` + `VBVMaxBitRate` | works | NotSupported | works | NotSupported | NotSupported | NotSupported | 3.2 |
| `bitrateMode: "quantizer"`, per-frame `quantizer` | `kVTEncodeFrameOptionKey_BaseFrameQP` | **ignored** | ignored | **ignored** | ignored | **works** | **works** | `SupportsBaseFrameQP` readable only on the low-latency encoders, 3.3 |
| fixed QP for a whole session | `Min` = `Max` `AllowedFrameQP` | works at start only | NotSupported | works at start only | NotSupported | works | works | mid-session change accepted but not applied on hardware, 3.3 |
| `framerate` | `ExpectedFrameRate` | ok | ok | ok | ok | ok | ok | rate control follows timestamps, 3.8 |
| `latencyMode: "realtime"` | `RealTime = true` | ok | ok | ok | ok | ok | ok | |
| | `AllowFrameReordering = false` | ok | ok | ok | ok | ok (already false) | ok | removes B-frames and DTS |
| | `MaxFrameDelayCount` | **NotSupported** | NotSupported | **NotSupported** | NotSupported | NotSupported | NotSupported | cannot be set anywhere, 3.4 |
| | `PrioritizeEncodingSpeedOverQuality`, `MaximumRealTimeFrameRate` | ok | NotSupported | ok | NotSupported | NotSupported | NotSupported | |
| | `EnableLowLatencyRateControl` (spec) | selects h264-ll | fails with Enable=false | selects hevc-ll | fails with Enable=false | | | 3.4 |
| `hardwareAcceleration: "prefer-hardware"` | Require = true | ok | | ok | | ok | ok | `UsingHardwareAcceleratedVideoEncoder` = 1 only on the two `ave` encoders, 3.5 |
| `hardwareAcceleration: "prefer-software"` | Enable = false | | ok | | ok | -12902 | -12902 | property unsupported on software |
| `scalabilityMode: "L1T2"` | `BaseLayerFrameRateFraction = 0.5` | NotSupported | NotSupported | NotSupported (`BaseLayerFrameRate` works) | NotSupported | **works** | **works** | 3.6 |
| `scalabilityMode: "L1T3"` | fraction 0.25 | NotSupported | NotSupported | NotSupported | NotSupported | set ok, **every frame fails** | set ok, **every frame fails** | 3.6 |
| `alpha: "keep"` | codec `muxa` + `AlphaChannelMode`, `TargetQualityForAlpha` | no | no | works | works | no | no | 3.7 |
| `encode(frame, {keyFrame: true})` | `kVTEncodeFrameOptionKey_ForceKeyFrame` | works | works | works (CRA unless `AllowOpenGOP=false`) | works | works | works | 3.9 |
| change `bitrate` while encoding | `VTSessionSetProperty(AverageBitRate)` | applied, no key frame | applied | applied | applied | applied | applied | 3.8 |
| change `framerate` while encoding | `VTSessionSetProperty(ExpectedFrameRate)` | accepted, no key frame | same | same | same | same | same | 3.8 |
| change `width`/`height` while encoding | none | **silently rescaled** | same | same | same | same | same | needs a new session, 3.8 |
| `avc.format` | none | 4-byte length prefix only | same | same | same | same | same | 2.2 |
| `colorSpace` | `ColorPrimaries`, `TransferFunction`, `YCbCrMatrix` | ok | ok | ok | ok | ok | ok | must be session properties, 2.5 |
| profile from `codec` string | `ProfileLevel` | H.264 values | H.264 except ConstrainedBaseline (-12902) | HEVC values | HEVC values | any value accepted | any value accepted | |

### 3.1 `bitrate`

```
bitrate h264-hw  create=noErr target1000k->1027 kbps (out=90)  target4000k->4105 kbps (out=90)
bitrate h264-sw  create=noErr target1000k->1043 kbps (out=90)  target4000k->4154 kbps (out=90)
bitrate hevc-hw  create=noErr target1000k->1107 kbps (out=90)  target4000k->3957 kbps (out=90)
bitrate hevc-sw  create=noErr target1000k->1105 kbps (out=90)  target4000k->4828 kbps (out=90)
bitrate h264-ll  create=noErr target1000k->996 kbps (out=90)  target4000k->3953 kbps (out=90)
bitrate hevc-ll  create=noErr target1000k->1053 kbps (out=90)  target4000k->4103 kbps (out=90)
```

All six follow `AverageBitRate` over 3 s of noisy content (hevc-sw 20% high at 4 Mbit/s). `[V-run]` On
easy content the hardware encoders undershoot far below the target (first run without noise: 4 Mbit/s
requested, 1449 kbit/s produced by h264-hw): the value is a ceiling on average, not a floor. `[V-run]` [UNSUPPORTED, see Verification]
Matches the header ("not a hard limit", `[V-hdr]` `VTCP.h:205-212`).

### 3.2 Constant and variable

```
cbr h264-hw  set=noErr out=90 err=0 -> 2330 kbps; inter-frame bytes mean=9766 sd=11570 min=174 max=70551; filler NALs=0
cbr h264-sw  set=kVTPropertyNotSupportedErr ...
cbr hevc-hw  set=noErr out=90 err=0 -> 2278 kbps; ...
cbr hevc-sw  set=kVTPropertyNotSupportedErr ...
cbr h264-ll  set=kVTPropertyNotSupportedErr ...
cbr hevc-ll  set=kVTPropertyNotSupportedErr ...
cbr-static h264-hw  ConstantBitRate 2000k -> 1667 kbps (inter-frame bytes mean=6983 min=203 max=10614, filler NALs=70) ; AverageBitRate 2000k -> 391 kbps
cbr-static hevc-hw  ConstantBitRate 2000k -> 1667 kbps (inter-frame bytes mean=6953 min=199 max=8334, filler NALs=73) ; AverageBitRate 2000k -> 291 kbps
datarate h264-hw  set=noErr -> 705 kbps (out=90 dropped=0)        (AverageBitRate 4 Mbit/s + DataRateLimits [125000 bytes, 1 s])
datarate h264-sw  set=noErr -> 4154 kbps (out=90 dropped=0)
datarate hevc-hw  set=noErr -> 725 kbps (out=90 dropped=0)
datarate hevc-sw  set=kVTPropertyNotSupportedErr -> 4828 kbps (out=90 dropped=0)
datarate h264-ll  set=noErr -> 3953 kbps (out=90 dropped=0)
datarate hevc-ll  set=noErr -> 4103 kbps (out=90 dropped=0)
vbr h264-hw  set VariableBitRate=noErr VBVMaxBitRate=noErr -> 2070 kbps (out=90 err=0)
vbr hevc-hw  set VariableBitRate=noErr VBVMaxBitRate=noErr -> 2063 kbps (out=90 err=0)
vbr h264-sw  set VariableBitRate=kVTPropertyNotSupportedErr VBVMaxBitRate=kVTPropertyNotSupportedErr ...   (same for hevc-sw, h264-ll, hevc-ll)
```

- **`ConstantBitRate` works on H.264 hardware and HEVC hardware here**, [UNSUPPORTED, see Verification] and nowhere else. With 90
  identical frames (nothing to code) CBR still produced 1667 kbit/s by inserting filler-data NAL units
  (H.264 type 12, HEVC type 38) in 70 of 90 samples, where average-bitrate mode produced 391 kbit/s.
  `[V-run]` Matches "The encoder will pad the frame" (`[V-hdr]` `VTCP.h:341-346`). A consumer that
  strips or mis-parses filler NALs will see it.
- `DataRateLimits` is a real cap on the hardware encoders (705 kbit/s under a 1 Mbit/s cap with a
  4 Mbit/s average target) and had no visible effect on h264-sw and the low-latency encoders in a 3 s
  clip although the set succeeded. `[V-run]`
- Setting `ConstantBitRate` after `AverageBitRate` on the same hardware session returned noErr for
  both although the header calls them incompatible (`[V-hdr]` `VTCP.h:338-339`). `[V-run]`
  (`AverageBitRate then ConstantBitRate=noErr/noErr`) Which one wins was not measured.

### 3.3 Quantizer

```
quantizer h264-hw  SupportsBaseFrameQP: copy=kVTPropertyNotSupportedErr value=NULL
   BaseFrameQP=20 per frame, no bitrate: out=60 err=0 dropped=0 -> 1613 kbps
   BaseFrameQP=40 per frame, no bitrate: out=60 err=0 dropped=0 -> 1613 kbps
   Quality=0.3: set=noErr out=60 -> 91 kbps
   Quality=0.8: set=noErr out=60 -> 2123 kbps
   ConstantQualityFactor=0.3: set=noErr out=60 -> 1613 kbps
   ConstantQualityFactor=0.8: set=noErr out=60 -> 1595 kbps
   Min=Max AllowedFrameQP=20 (+AverageBitRate 2000k): setMax=noErr setMin=noErr out=60 dropped=0 -> 1503 kbps
   Min=Max AllowedFrameQP=40 (+AverageBitRate 2000k): setMax=noErr setMin=noErr out=60 dropped=0 -> 96 kbps
quantizer h264-ll  SupportsBaseFrameQP: copy=noErr value=1
   BaseFrameQP=20 per frame, no bitrate: out=60 err=0 dropped=0 -> 1386 kbps
   BaseFrameQP=40 per frame, no bitrate: out=60 err=0 dropped=0 -> 109 kbps
quantizer hevc-ll  SupportsBaseFrameQP: copy=noErr value=1
   BaseFrameQP=20 per frame, no bitrate: out=60 err=0 dropped=0 -> 744 kbps
   BaseFrameQP=40 per frame, no bitrate: out=60 err=0 dropped=0 -> 100 kbps
qpstep h264-hw  setMax=noErr setMin=noErr avg bytes/frame at QP22=4940 at QP38=4765 keys at src=[0] out=60
qpfixed h264-hw  RealTime+noReorder, Min=Max=22 for the whole session -> 1219 kbps
qpfixed h264-hw  RealTime+noReorder, Min=Max=38 for the whole session -> 137 kbps
```

- Per-frame QP (`BaseFrameQP`) works **only on the low-latency encoders**. On the four ordinary
  encoders it is silently ignored: no error, identical output. `[V-run]` Consistent with the header
  ("If this FrameOptionKey is set for encoder which does not support it, it will be ignored",
  `[V-hdr]` `VTCP.h:904-906`).
- The hardware encoders accept `MinAllowedFrameQP = MaxAllowedFrameQP` as a session-wide fixed QP when
  set before the first frame, but a change between frames returns noErr and has no effect
  (`qpstep`: 4940 against 4765 bytes per frame where a whole-session QP 38 gives about 570). `[V-run]`
- `Quality` moves the bitrate on hardware (0.3: 91 kbit/s, 0.8: 2123 kbit/s) and on hevc-sw; the
  header says it selects a fixed QP "for some formats" (`[V-hdr]` `VTCP.h:262-263`). `[V-run]`
- `ConstantQualityFactor` (new in macOS 27, `[V-hdr]` `VTCP.h:1602`) is accepted by the hardware
  encoders and made no difference on this content when set alone. `[V-run]` Not understood; open.
- Quirk: on hevc-sw `VTSessionSetProperty(Quality, 0.3)` returned -12902 while the value was stored
  and applied (`Quality=0.3 again -> kVTParameterErr ; read back=0.300000011920929`; bitrate changed
  from 2477 to 115 kbit/s); `0.5` returned noErr. `[V-run]`

### 3.4 `latencyMode: "realtime"`

- `MaxFrameDelayCount` cannot be set on any of the six (`NotSupported` on every column of the
  `MaxFrameDelayCount=0` and `=1` rows). It is listed read-only on the two hardware encoders and reads
  3. `[V-run]` The header documents it as read/write (`[V-hdr]` `VTCP.h:580`).
- What actually removes delay: `AllowFrameReordering = false`. With that, both hardware encoders and
  both low-latency encoders emit each frame about 1.5 ms after it is submitted at 640x360, with no
  dependence on later frames (5.1). `RealTime` alone leaves the 3-frame reordering delay in place.
  `[V-run]`
- GOP shape (K key, P referenced, p not referenced): `[V-run]`

```
gop h264-hw  default:           KPPppPPppPpPpPpPpPpPpPpPpPpPpP
gop h264-hw  noReorder only:     KpPpPpPpPpPpPpPpPpPpPpPpPpPpPp
gop h264-hw  RealTime only:      KPPppPPppPpPpPpPpPpPpPpPpPpPpP
gop h264-hw  RealTime+noReorder: KPPPPPPPPPPPPPPPPPPPPPPPPPPPPP
gop hevc-hw  noReorder only:     KpPpPpPpPpPpPpPpPpPpPpPpPpPpPp
gop h264-sw  noReorder only:     KPPPPPPPPPPPPPPPPPPPPPPPPPPPPP
gop h264-ll  default:           KPPPPPPPPPPPPPPPPPPPPPPPPPPPPP
```

  With reordering off and `RealTime` unset, the hardware encoders make every second P frame
  non-referenced (droppable) on their own; adding `RealTime = true` makes every frame referenced.
- The low-latency specification key: `[V-run]`

```
CREATE avc1 low-latency             codec=avc1 -> noErr encoderID=com.apple.videotoolbox.videoencoder.h264.rtvc usingHW=kVTPropertyNotSupportedErr
CREATE hvc1 low-latency             codec=hvc1 -> noErr encoderID=com.apple.videotoolbox.videoencoder.hevc.rtvc usingHW=kVTPropertyNotSupportedErr
lowlatency avc1 + EnableHardware=false -> kVTParameterErr
lowlatency avc1 + RequireHardware -> noErr encoderID=com.apple.videotoolbox.videoencoder.h264.rtvc usingHW=kVTPropertyNotSupportedErr
lowlatency hvc1 + EnableHardware=false -> kVTParameterErr
lowlatency hvc1 + RequireHardware -> noErr encoderID=com.apple.videotoolbox.videoencoder.hevc.rtvc usingHW=kVTPropertyNotSupportedErr
```

  It works for **both H.264 and HEVC**, selects a different encoder, coexists with
  `RequireHardware`, and fails with -12902 when hardware is forbidden. That it runs on the hardware
  engine is `[I]` from those two facts plus its CPU cost (about 0.7 CPU-ms per 1080p frame against
  30 ms for the software H.264 encoder, section 6); the session itself will not say, because
  `UsingHardwareAcceleratedVideoEncoder` is unsupported on it.
- The low-latency encoders ignore `AllowTemporalCompression = false` (pattern stays `KPPPP...`) but
  obey `MaxKeyFrameInterval = 1`. `[V-run]` (`intra h264-ll ...`)
- `SupportedPresetDictionaries` (`[V-hdr]` `VTCP.h:1616`) is present on hardware and low-latency
  encoders; its contents were not dumped. Open.

### 3.5 `hardwareAcceleration`

```
CREATE avc1 default                 codec=avc1 -> noErr encoderID=com.apple.videotoolbox.videoencoder.ave.avc usingHW=1
CREATE avc1 require-hw              codec=avc1 -> noErr encoderID=com.apple.videotoolbox.videoencoder.ave.avc usingHW=1
CREATE avc1 sw-only                 codec=avc1 -> noErr encoderID=com.apple.videotoolbox.videoencoder.h264 usingHW=kVTPropertyNotSupportedErr
CREATE hvc1 sw-only                 codec=hvc1 -> noErr encoderID=com.apple.videotoolbox.videoencoder.hevc.vcp usingHW=kVTPropertyNotSupportedErr
err create: avc1 default spec at 5120x2880                       -> noErr (encoderID=com.apple.videotoolbox.videoencoder.h264)
err create: avc1 RequireHardware at 5120x2880                    -> kVTInvalidSessionErr
err create: avc1 EncoderID=h264 software + RequireHardware       -> noErr (encoderID=com.apple.videotoolbox.videoencoder.h264)
```

- A NULL specification picks hardware (`[V-hdr]` `VTCP.h:790`: enabled by default since 10.15) and
  **falls back to software without telling** when the size is outside the hardware range. `[V-run]`
- `UsingHardwareAcceleratedVideoEncoder` returns -12900 on software and low-latency sessions; only the
  two `ave` encoders answer. The header says "assumed false by default" (`[V-hdr]` `VTCP.h:822`).
  The reliable discriminator is `kVTCompressionPropertyKey_EncoderID`. `[V-run]`
- An explicit software `EncoderID` beats `RequireHardware` (session created, software encoder). `[V-run]`

### 3.6 `scalabilityMode`

```
svc h264-ll  fraction=0.50 set=noErr pattern=KpPpPpPpPpPpPpPpPpPpPpPpPpPpPpPp nal_ref_idc=10101010101010101010101010101010
svc hevc-ll  fraction=0.50 set=noErr pattern=KpPpPpPpPpPpPpPpPpPpPpPpPpPpPpPp temporal_id=01010101010101010101010101010101
     hvcC numTemporalLayers=1 temporalIdNested=0
svc h264-hw  fraction=0.50 set=kVTPropertyNotSupportedErr ...          (same for h264-sw, hevc-hw, hevc-sw)
svcfrac h264-ll  fraction=0.750 out=0 err=24 firstErr=kVTVideoDecoderUnsupportedDataFormatErr pattern=EEEEEEEEEEEEEEEEEEEEEEEE
svcfrac h264-ll  fraction=0.250 out=0 err=24 firstErr=kVTVideoDecoderUnsupportedDataFormatErr pattern=EEEEEEEEEEEEEEEEEEEEEEEE
svcfrac hevc-ll  fraction=0.250 out=0 err=24 firstErr=kVTVideoDecoderUnsupportedDataFormatErr ...
svc hevc-hw BaseLayerFrameRate=15 pattern=KpPpPpPpPpPpPpPpPpPpPpPpPpPpPpPp temporal_id=01010101010101010101010101010101 levels=01010101010101010101010101010101
```

- **L1T2 works on the two low-latency encoders with `BaseLayerFrameRateFraction = 0.5`.** Layering
  verified in the bitstream: H.264 enhancement frames have `nal_ref_idc = 0`, HEVC enhancement frames
  have temporal id 1; both carry `IsDependedOnByOthers = false`. `[V-run]`
- **L1T3 is not available through the public key.** Any fraction other than 0.5 and 1.0 (0.75, 0.6,
  0.4, 0.34, 0.25, 0.125 tried) is accepted by `VTSessionSetProperty` and then every frame's callback
  reports -12910 (the constant is named `kVTVideoDecoderUnsupportedDataFormatErr`, `[V-hdr]`
  `VTErrors.h:39`). `[V-run]`
- The HEVC low-latency `hvcC` says `numTemporalLayers=1` while the stream uses two (the SPS says
  `max_sub_layers=2`). `[V-run]`
- The ordinary HEVC hardware encoder has its own route: `BaseLayerFrameRate = 15` at 30 fps gives the
  same two-layer structure and attaches `HEVCTemporalLevelInfo`. The ordinary H.264 hardware encoder
  has neither key. `[V-run]`

### 3.7 `alpha`

```
alpha muxa-hw  input=BGRA create=noErr out=20 err=0 kbps=1361 NALs with nuh_layer_id!=0: 21 | subtype=hvc1 ContainsAlphaChannel=1 AlphaChannelMode=StraightAlpha paramSets=6 atoms=hvcC
alpha muxa-hw  input=v0a8 create=noErr out=20 err=0 kbps=1201 NALs with nuh_layer_id!=0: 21 | ...
alpha muxa-sw  input=BGRA create=noErr out=20 err=0 kbps=1600 NALs with nuh_layer_id!=0: 20 | ...
alpha-plain hevc-hw  out=10 err=0 layer1 NALs=0
```

- HEVC with alpha works in hardware and software from BGRA and from `'v0a8'` (NV12 plus an alpha
  plane) input. The session is created with codec `'muxa'`; the output format description says
  `'hvc1'` with `ContainsAlphaChannel = 1`, six parameter sets, and the alpha picture in
  `nuh_layer_id` 1. `[V-run]`
- A plain `'hvc1'` or `'avc1'` session fed BGRA with non-opaque alpha drops the alpha without any
  error. `[V-run]`
- Round trip: alpha plane PSNR 49.1 dB when the decoder is told about alpha, 7.7 dB (alpha lost) when
  it is given only the `hvcC` bytes (8.3). `[V-run]`

### 3.8 Changes while encoding

```
midbitrate h264-hw  set=noErr keys at src=[0] avg bytes/frame src20-59=16811 (4035 kbps) src80-119=2211 (531 kbps) out=120 dropped=0 formatDescChanged=0
midbitrate hevc-sw  set=noErr keys at src=[0] avg bytes/frame src20-59=16335 (3920 kbps) src80-119=423 (101 kbps) out=120 dropped=0 formatDescChanged=0
midbitrate hevc-ll  set=noErr keys at src=[0] avg bytes/frame src20-59=14883 (3572 kbps) src80-119=1867 (448 kbps) out=120 dropped=0 formatDescChanged=0
midframerate h264-hw  set=noErr keys at src=[0] avg bytes/frame at 30fps=8292 (1990 kbps), at 15fps=14766 (1772 kbps) out=90 dropped=0
midresolution h264-hw  EncodeFrame firstErr=noErr at frame -1; callback firstErr=noErr; CompleteFrames=noErr; outputs=60; output dims changed=0 (last 1280x720); keys at src=[0]
```

- `AverageBitRate` set between two `EncodeFrame` calls (no flush) takes effect on all six encoders
  with **no key frame and no new format description**. Hardware and low-latency settle near the new
  target within 20 frames; the software encoders undershoot it at first (175 and 101 kbit/s for a
  500 kbit/s target). `[V-run]`
- `ExpectedFrameRate` can be changed the same way; no key frame. Bytes per frame doubled when the
  timestamps went to 15 fps, i.e. rate control follows the presentation timestamps. `[V-run]`
- **Resolution cannot change inside a session**, and VideoToolbox does not say so: frames of another
  size are accepted and silently scaled to the session size (all six: no error, output stays
  1280x720, no key frame). `[V-run]`

### 3.9 Per-frame key frame

```
forcekey h264-hw  reorder=0: src20 is_key=1 (VCL nal_type=5) output position of src20=20, of src19=19; outputs after it with earlier pts=0; keys at src=[0,20] ...
forcekey hevc-ll  reorder=0: src20 is_key=1 (VCL nal_type=20) output position of src20=20, of src19=19; ...
forcekey h264-hw  reorder=1: src20 is_key=1 (VCL nal_type=5) output position of src20=20, of src19=19; outputs after it with earlier pts=0; ...
forcekey hevc-hw  reorder=1: src20 is_key=1 (VCL nal_type=21) output position of src20=17, of src19=20; outputs after it with earlier pts=3; ...
forcekey hevc-sw  reorder=1: src20 is_key=1 (VCL nal_type=19) output position of src20=20, of src19=19; ...
```

- The frame submitted with `ForceKeyFrame = true` came out as a key frame on every encoder, in every
  mode tried (10 of 10). `[V-run]` The header only promises best effort (`[V-hdr]` `VTCP.h:877-878`).
- Without reordering it is the very next output. With reordering it is the next output in decode
  order on H.264 and HEVC software; on HEVC hardware it is a CRA emitted *before* three earlier
  frames (2.4). `[V-run]`

## 4. Input

Probe: `p4_input.m`, 1920x1080.

### 4.1 Native formats and the pool

`kVTCompressionPropertyKey_VideoEncoderPixelBufferAttributes` (`[V-hdr]` `VTCP.h:112`): `[V-run]`

```
attrs h264-hw  VideoEncoderPixelBufferAttributes(noErr): formats=[420v 420f 422v 422f 444v 444f L008 &8v0 &8f0 ... (lossless- and lossy-compressed variants)]
      other keys: { BytesPerRowAlignment = 64; CacheMode = ( 1024, 0, 256, 512, 768, 1280 ); Height = 1080; IOSurfaceProperties = { }; IOSurfaceWiringAssertion = 1; PlaneAlignment = 64; Width = 1920; }
attrs h264-sw  VideoEncoderPixelBufferAttributes(noErr): formats=[420v 420f 2vuy]
attrs hevc-hw  VideoEncoderPixelBufferAttributes(noErr): formats=[420v 420f x420 xf20 422v 422f x422 xf22 444v 444f x444 xf44 L008 L010 p420 pf20 ... ]
attrs hevc-sw  VideoEncoderPixelBufferAttributes(noErr): formats=[x420 xf20 v216 420f 420v L010 L008 Y10B]
attrs h264-ll  VideoEncoderPixelBufferAttributes(noErr): formats=[&8v0 &8f0 -8v0 /8v0 |8v0 -8f0 /8f0 |8f0 420f 420v]
attrs hevc-ll  VideoEncoderPixelBufferAttributes(noErr): formats=[&8v0 &8f0 &xf4 &xv4 ... x420 xf20 420f 420v 444f 444v L008 x444 xf44 L010 hdis v0a8]
```

- NV12 video and full range (`420v`, `420f`) are native on all six. P010 (`x420`, `xf20`) is native
  on the HEVC encoders only. **BGRA is native on none.** Every list asks for IOSurface backing. `[V-run]`
- `VTCompressionSessionGetPixelBufferPool` returned a pool on every session, also when
  `sourceImageBufferAttributes` was NULL (then `420v`, or `x420` for hevc-sw, or the
  lossless-compressed `&8v0` for the low-latency encoders). `[V-run]`
- With `sourceImageBufferAttributes` naming a format, the pool hands out IOSurface-backed buffers of
  **that** format, and `PixelBufferPoolIsShared` tells whether the encoder takes it directly: `[V-run]`

```
pool h264-hw  source=420v shared=1 pool=yes poolFormats=[420v] hasIOSurfaceKey=1 buffer: 420v 1920x1080 iosurface=YES planes=2 bytesPerRow0=1920 attachments={ }
pool h264-hw  source=BGRA shared=0 pool=yes poolFormats=[BGRA] hasIOSurfaceKey=1 buffer: BGRA 1920x1080 iosurface=YES planes=0 bytesPerRow0=7680 attachments={ }
pool h264-hw  source=x420 shared=0 ...      pool hevc-hw  source=x420 shared=1 ...      pool hevc-ll  source=x420 shared=0 ...
pool hevc-hw  source=y420 shared=0 ...
```

  `shared=0` is the header's "separate pools are used because the video encoder's and the client's
  pixel buffer attributes were incompatible" (`[V-hdr]` `VTCP.h:95-103`), i.e. a conversion per frame.
  It is a cheap, exact way for the host to know, before the first frame, whether a format converts.

### 4.2 What conversion costs

120 frames, unpaced, `RealTime = true`, no reordering. CPU-milliseconds per frame, "self" = the probe
process, "xpc" = the encoder service working for it (section 6 explains the split): `[V-run]`

```
input 420v IOSurface         h264-hw  278.8 fps  cpu/frame self=0.08 ms xpc=0.13 ms     hevc-hw  263.9 fps  self=0.09 ms xpc=0.15 ms
input 420v malloc            h264-hw  279.4 fps  cpu/frame self=0.16 ms xpc=0.11 ms     hevc-hw  264.9 fps  self=0.20 ms xpc=0.15 ms
input 420f IOSurface         h264-hw  279.6 fps  cpu/frame self=0.08 ms xpc=0.13 ms     hevc-hw  264.9 fps  self=0.07 ms xpc=0.12 ms
input BGRA IOSurface         h264-hw  278.4 fps  cpu/frame self=0.42 ms xpc=0.17 ms     hevc-hw  263.6 fps  self=0.39 ms xpc=0.17 ms
input BGRA malloc            h264-hw  278.2 fps  cpu/frame self=1.63 ms xpc=0.21 ms     hevc-hw  263.0 fps  self=1.66 ms xpc=0.22 ms
input x420 IOSurface (P010)  h264-hw  276.5 fps  cpu/frame self=0.64 ms xpc=0.26 ms     hevc-hw  261.4 fps  self=0.19 ms xpc=0.25 ms
input y420 malloc (I420)     h264-hw  277.5 fps  cpu/frame self=0.61 ms xpc=0.25 ms     hevc-hw  262.6 fps  self=0.61 ms xpc=0.25 ms
```

(two encoders are joined per row here; the full per-encoder lines, including the software and
low-latency encoders, are in `$O/p4_cost_a.out`, `p4_cost_b.out`, `p4_cost_c.out`. The last two rows
were measured in a separate, later run under different machine load, and an earlier run of the same
two rows gave self=0.46 / 0.15 and 0.35 / 0.31 ms: treat differences below about 0.3 ms as noise.)

- Native format in an IOSurface: about 0.08 CPU-ms per 1080p frame in the caller. The same NV12 data
  in plain memory: about 0.16 to 0.20 ms (one copy into an IOSurface, `[I]` for the mechanism).
- BGRA in an IOSurface: about 0.4 ms (5x). BGRA in plain memory: about 1.6 ms (20x), still under 5% of
  a core at 30 fps. Throughput did not drop in the final run; in an earlier run on a busier machine
  BGRA-from-memory fell to 149 fps.
- 10-bit input into H.264 is converted to 8 bits without error; into HEVC with no profile set it
  selects a 10-bit stream by itself (`p010-default hevc-hw ... BitsPerComponent=10`). `[V-run]`
- Exotic inputs: `L008` and 64-bit ARGB are converted by h264-hw, h264-sw and hevc-hw; the
  low-latency encoders fail those frames in the callback with -12905
  (`kVTPixelTransferNotSupportedErr`) and hevc-sw with -12902. `[V-run]` (`err encode ...` lines)
- A frame from a decoder: `VTDecompressionSession` hands out `420v`/`420f` (or 10-bit) IOSurface
  buffers (`native decoder output ...: 420v iosurface=YES`, section 8), which is exactly the
  encoder-native shared-pool format. That such a buffer goes through without conversion follows from
  the two observations; the direct decoder-to-encoder hand-off was not run. `[I]`
- A frame from a guest GPU texture (BGRA/RGBA IOSurface) always costs the BGRA conversion above;
  avoiding it needs the guest to render NV12 itself. `[I]`

## 5. Back-pressure and latency

Probe: `p5_backpressure.m`.

### 5.1 Frames in against frames out (640x360, submitted every 33.3 ms)

"held" = frames submitted minus frames output, sampled when each `EncodeFrame` returns. `[V-run]`

```
latency h264-hw  default(reorder on)  out before Complete=58/60  held: max=4 at-end=2  NumberOfPendingFrames max=4  lat ms min/avg/max=1.4/22.9/105.4  ...
latency h264-hw  noReorder            out before Complete=59/60  held: max=1 at-end=1  NumberOfPendingFrames max=1  lat ms min/avg/max=1.1/1.5/13.0  ...
latency h264-hw  RealTime+noReorder   out before Complete=59/60  held: max=1 at-end=1  NumberOfPendingFrames max=1  lat ms min/avg/max=1.3/1.6/6.3  ...
latency h264-hw  RealTime+reorder     out before Complete=58/60  held: max=4 at-end=2  NumberOfPendingFrames max=4  lat ms min/avg/max=1.3/22.3/103.1  ...
latency h264-sw  noReorder            out before Complete=46/60  held: max=14 at-end=14  NumberOfPendingFrames max=14  lat ms min/avg/max=431.6/436.7/443.1  2nd output appeared after 16 submits ... CompleteFrames took 22.5 ms and released 14
latency h264-sw  RealTime+noReorder   out before Complete=46/60  held: max=14 at-end=14  ... lat ms min/avg/max=430.2/435.8/442.5 ...
latency hevc-hw  default(reorder on)  out before Complete=57/60  held: max=4 at-end=3  ... lat ms min/avg/max=1.7/52.1/106.6 ...
latency hevc-hw  RealTime+noReorder   out before Complete=59/60  held: max=1 at-end=1  ... lat ms min/avg/max=1.4/1.7/8.9 ...
latency hevc-sw  noReorder            out before Complete=60/60  held: max=0 at-end=0  NumberOfPendingFrames max=0  lat ms min/avg/max=5.0/43.6/228.3  ... EncodeFrame call max=228.3 ms ...
latency hevc-sw  default(reorder on)  out before Complete=57/60  held: max=3 at-end=3 ...
latency h264-ll  RealTime+noReorder   out before Complete=59/60  held: max=2 at-end=1  ... lat ms min/avg/max=1.6/2.6/42.2 ...
latency hevc-ll  RealTime+noReorder   out before Complete=59/60  held: max=1 at-end=1  ... lat ms min/avg/max=1.4/1.8/9.0 ...
```

| Encoder | Reordering on | Reordering off |
|---|---|---|
| h264-hw, hevc-hw | up to 4 frames in flight, a frame leaves up to about 105 ms (3 frame periods) after it entered | **no frame is held**: output about 1.5 ms after submission |
| h264-ll, hevc-ll | (not available) | no frame is held, about 2 ms |
| hevc-sw | 3 frames held | synchronous: the output callback has run before `EncodeFrame` returns; the call blocks for the encode time |
| h264-sw | 15 frames held | **14 frames held (about 430 ms at 30 fps), also with `RealTime = true`** |

- The software H.264 encoder cannot be made low-delay with any property tried; only
  `CompleteFrames` releases its 14 frames. `[V-run]` [REFUTED, see Verification]
- `kVTCompressionPropertyKey_NumberOfPendingFrames` (`[V-hdr]` `VTCP.h:92`) tracked the probe's own
  count exactly in every run. `[V-run]`

### 5.2 `VTCompressionSessionCompleteFrames`

```
complete h264-hw  after 20 submits: 18 out | CompleteFrames(pts of frame 9)=noErr 1.7 ms -> 20 out, highest src=19, frames<=9 still missing=0 | CompleteFrames(invalid)=noErr 0.2 ms -> 20 out | 20 more frames: 40 out total, key frames among them=0 (frame 20 key=0) | idle CompleteFrames=noErr 0.16 ms
         output order (src index, K=key, | = the three CompleteFrames boundaries): K0 4 2 1 3 6 5 7 9 8 11 10 13 12 15 14 17 16 |19 18 |21 20 23 22 ...
complete h264-sw  after 20 submits: 5 out | CompleteFrames(pts of frame 9)=noErr 17.5 ms -> 20 out, highest src=19, ... | 20 more frames: 40 out total, key frames among them=0 (frame 20 key=0) | ...
flushrace h264-hw  RealTime=0 rep=0 CompleteFrames=noErr callbacks finished when it returned=40/40, 600 ms later=40
```

- `CompleteFrames(kCMTimeInvalid)` emits everything pending and returns only after **every output
  callback has returned** (48 runs with a callback that sleeps 20 ms: 40/40 or 120/120 each time).
  `[V-run]` [UNSUPPORTED, see Verification] Header: "all pending frames will be emitted before the function returns" (`[V-hdr]`
  `VTCS.h:328-331`).
- A numeric timestamp is a lower bound only: `CompleteFrames(pts of frame 9)` flushed all 20 frames on
  all four encoders. `[V-run]`
- It does **not** end the GOP: the frame after a flush was not a key frame on any encoder, and
  encoding continued normally. With reordering on, the flush closes the current mini-GOP early
  (`|19 18 |`). `[V-run]` This is the WebCodecs `flush()` behaviour, with no need to force a key
  frame afterwards.
- With nothing pending it costs 0.02 to 0.2 ms. `[V-run]`
- One unexplained observation: in one of three runs of the `burst` test (hevc-hw, `RealTime = false`,
  sleeping callback, 120 frames) only 117 callbacks had been recorded when `CompleteFrames` returned.
  It did not recur in 2 further burst runs or in 48 dedicated `flushrace` runs. Not explained; open.

### 5.3 Submitting faster than real time (1920x1080, no pacing)

```
burst h264-hw  RealTime=false                         submit loop 552 ms (1.84 ms/call avg, 23.1 max), all output at 582 ms; held max=15; NumberOfPendingFrames max=15; outputs=300 dropped(cb)=0 dropped(sync flag)=0 EncodeFrame errors=0; calls without Asynchronous flag=0/300
burst h264-hw  RealTime=true                          submit loop 1053 ms (3.51 ms/call avg, 10.5 max), all output at 1082 ms; held max=8; NumberOfPendingFrames max=8; outputs=300 ...
burst h264-hw  RealTime=true, callback sleeps 20 ms   submit loop 2375 ms (19.78 ms/call avg, 31.7 max), all output at 2543 ms; held max=8; ... outputs=120 ...
burst hevc-hw  RealTime=false                         submit loop 620 ms (2.06 ms/call avg, 28.6 max), ...; held max=15; ...
burst h264-ll  RealTime=true                          submit loop 1204 ms (4.01 ms/call avg, 8.2 max), all output at 1224 ms; held max=4; NumberOfPendingFrames max=4; outputs=299 dropped(cb)=1 ...
burst h264-sw  RealTime=false                         submit loop 2005 ms (6.68 ms/call avg, 29.9 max), ...; held max=17; ...
overload hevc-sw RealTime=1: submit loop took 2919 ms for a 1500 ms timeline (EncodeFrame avg 64.9 ms, max 104.9 ms); outputs when submit loop ended=45; held max=0; pending max=0; final outputs=45 dropped=0/0; drained at 2919 ms
```

- **`EncodeFrame` is the back-pressure**: it blocks the caller once a fixed number of frames is in
  flight. The bound observed: 15 (hardware, `RealTime` false), 8 (hardware, `RealTime` true), 4
  (low-latency), 17 (H.264 software), 0 (HEVC software, fully synchronous). `[V-run]` Nothing in the
  public headers states these numbers.
- A slow output callback propagates straight to the submitter: with a 20 ms callback, each
  `EncodeFrame` call took about 20 ms. `[V-run]` Output callbacks are serialized (5.4).
- **Nothing is dropped for being late.** No frame was dropped in any burst or overload run, with or
  without `RealTime`; an encoder that cannot keep up (HEVC software at 1080p) simply makes the caller
  wait (2.9 s to submit 1.5 s of video). `[V-run]` The only drops seen anywhere were rate-control
  drops on the low-latency encoders (callback with `kVTEncodeInfo_FrameDropped` and no sample buffer,
  `dropped(cb)=1`), which is the documented behaviour (`[V-hdr]` `VTCS.h:75-78`).
- `RealTime = true` slows the H.264 hardware encoder when frames arrive faster than real time
  (300 frames in 1053 ms against 552 ms). `[V-run]`
- Timestamps are not validated: a repeated PTS, an earlier PTS and `kCMTimeInvalid` were all accepted
  and encoded on the four ordinary encoders (`same PTS again=noErr ; earlier PTS=noErr ; invalid
  PTS=noErr ... outputs=4 of 4`), although the header requires increasing timestamps (`[V-hdr]`
  `VTCS.h:229`). `[V-run]`

### 5.4 Callback thread

```
    submitting thread id=650806 qos=0x21
thread h264-hw  callbacks=30 on 1 distinct thread(s); on the submitting thread=0 (of which during CompleteFrames=0); first callback thread name="com.apple.coremedia.sharedRootQueue.47" qos=0x0; callbacks with Asynchronous info flag=30; timestamps non-decreasing=1
thread h264-sw  callbacks=30 on 2 distinct thread(s); on the submitting thread=0 ...; callbacks with Asynchronous info flag=0; ...
thread hevc-sw  callbacks=30 on 1 distinct thread(s); on the submitting thread=0 ...
```

- The output callback never ran on the submitting thread, not even for the synchronous HEVC software
  encoder and not during `CompleteFrames` (0 of 180 callbacks). It runs on a CoreMedia dispatch
  thread; one at a time. `[V-run]` Header: "may be called asynchronously, on a different thread"
  (`[V-hdr]` `VTCS.h:133`).
- The `kVTEncodeInfo_Asynchronous` flag is set on hardware callbacks only; it says nothing useful
  about the thread. `[V-run]`

## 6. Throughput and CPU

Probe: `p6_throughput.m`. NV12 IOSurface input, 12 distinct frames with +-4 luma noise. "realtime" =
`RealTime = true`, no reordering, `PrioritizeEncodingSpeedOverQuality` where supported; "quality" =
`RealTime = false`, reordering on. "unpaced" measures the maximum rate; "paced" submits at the target
rate for 3 s and reports CPU time divided by wall time.

**Where the CPU time goes.** The software encoders do not run in the calling process: their CPU time
appears in a `VTEncoderXPCService` process started for the client. `[V-run]` (h264-sw: 0.4 ms per
frame in the caller, 31 ms in the service.) The hardware encoders also show a small amount there
(about 0.1 ms per frame), so hardware sessions go through the same service. `[V-run]` The CPU columns
are caller + that service; the service is identified with `responsibility_get_pid_responsible_for_pid`
(no public header; measurement aid in `vtcommon.h` only). Kernel and media-engine time is not included.

```
### throughput 1920x1080 @ 30 fps target, 6000000 bit/s ...
    machine load average at start (1/5/15 min): 10.28 15.27 14.16
encoder  preset   | unpaced: frames   fps   x-realtime  cpu-ms/frame(self+xpc)  kbps | paced 30 fps: frames wall-s  CPU%-of-one-core (self + xpc)  dropped
h264-hw  realtime |           240    278.9    9.30x        0.23 (0.09 + 0.14)     6031 |                90   2.98      1.2% (0.5% + 0.7%)  0
h264-hw  quality  |           240    458.6   15.29x        0.18 (0.06 + 0.12)     6036 |                90   2.98      1.1% (0.4% + 0.7%)  0
hevc-hw  realtime |           240    444.9   14.83x        0.19 (0.07 + 0.12)     6040 |                90   2.98      1.2% (0.5% + 0.8%)  0
hevc-hw  quality  |           240    465.0   15.50x        0.18 (0.06 + 0.11)     6015 |                90   2.98      1.0% (0.4% + 0.6%)  0
h264-ll  realtime |           240    251.5    8.38x        0.74 (0.41 + 0.33)     5878 |                90   2.98      2.7% (1.5% + 1.3%)  0
hevc-ll  realtime |           240    238.0    7.93x        0.60 (0.34 + 0.26)     6017 |                90   2.98      2.6% (1.4% + 1.2%)  0
h264-sw  realtime |           115    171.4    5.71x       31.71 (0.41 + 31.30)     6061 |                90   3.04     94.2% (1.4% + 92.8%)  0
h264-sw  quality  |           115    188.7    6.29x       29.71 (0.39 + 29.32)     6041 |                90   3.04     88.3% (1.4% + 86.9%)  0
hevc-sw  realtime |            11     12.4    0.41x      537.75 (0.14 + 537.62)     5572 |              not run: encoder is slower than 30 fps here
hevc-sw  quality  |            11     20.0    0.67x      319.73 (0.10 + 319.63)     1523 |              not run: encoder is slower than 30 fps here

### 1920x1080 @ 60 fps target, 9000000 bit/s        machine load average at start: 8.03 14.07 13.77
h264-hw  realtime |           240    279.0    4.65x        0.12 (0.05 + 0.08)     8974 |               180   2.99      1.2% (0.5% + 0.8%)  0
h264-hw  quality  |           240    460.4    7.67x        0.12 (0.04 + 0.08)     8931 |               180   2.99      1.0% (0.4% + 0.6%)  0
hevc-hw  realtime |           240    445.9    7.43x        0.12 (0.04 + 0.07)     9004 |               180   2.99      1.7% (0.6% + 1.1%)  0
hevc-hw  quality  |           240    467.8    7.80x        0.12 (0.04 + 0.08)     9064 |               180   2.99      1.8% (0.7% + 1.1%)  0
h264-ll  realtime |           240    261.8    4.36x        0.50 (0.29 + 0.21)     8800 |               180   2.99      4.7% (2.5% + 2.2%)  0
hevc-ll  realtime |           240    241.0    4.02x        0.54 (0.31 + 0.23)     9592 |               180   2.99      4.5% (2.5% + 2.0%)  0
h264-sw  realtime |           115    193.4    3.22x       26.88 (0.36 + 26.52)     8943 |               180   3.05    158.2% (2.4% + 155.8%)  0
h264-sw  quality  |           115    213.2    3.55x       26.66 (0.35 + 26.32)     8732 |               180   3.05    161.7% (2.5% + 159.1%)  0
hevc-sw  realtime |            11     14.1    0.23x      464.99 (0.16 + 464.83)     9045 |              not run: encoder is slower than 60 fps here
hevc-sw  quality  |            11     22.8    0.38x      276.04 (0.10 + 275.94)     2297 |              not run: encoder is slower than 60 fps here

### 3840x2160 @ 30 fps target, 20000000 bit/s       machine load average at start: 7.29 13.18 13.45, at end: 18.47
h264-hw  realtime |           120     73.4    2.45x        0.20 (0.07 + 0.13)    20044 |                90   2.99      0.8% (0.3% + 0.5%)  0
h264-hw  quality  |           120    131.1    4.37x        0.24 (0.08 + 0.16)    19880 |                90   3.00      1.1% (0.4% + 0.7%)  0
hevc-hw  realtime |           120    129.1    4.30x        0.17 (0.06 + 0.12)    19873 |                90   2.99      1.0% (0.3% + 0.7%)  0
hevc-hw  quality  |           120    139.8    4.66x        0.22 (0.07 + 0.15)    18551 |                90   3.00      1.1% (0.4% + 0.7%)  0
h264-ll  realtime |           120     73.0    2.43x        0.55 (0.12 + 0.43)    19625 |                90   2.98      2.0% (0.5% + 1.5%)  0
hevc-ll  realtime |           120     67.4    2.25x        0.53 (0.13 + 0.40)    21384 |                90   2.98      1.9% (0.5% + 1.4%)  0
h264-sw  realtime |            28     39.4    1.31x      123.09 (0.14 + 122.95)    19469 |                90   3.25    329.1% (0.5% + 328.6%)  0
h264-sw  quality  |            28     12.6    0.42x      120.84 (0.15 + 120.69)    19799 |              not run: encoder is slower than 30 fps here
hevc-sw  realtime |             6      4.1    0.14x     2285.79 (0.22 + 2285.57)    18325 |              not run: encoder is slower than 30 fps here
hevc-sw  quality  |             6      2.7    0.09x     1995.95 (0.24 + 1995.71)    10133 |              not run: encoder is slower than 30 fps here
```

Reading, all `[V-run]` and all on a machine that was busy with other work:

| | 1080p30 | 1080p60 | 2160p30 |
|---|---|---|---|
| H.264 hardware | 279 to 459 fps max; about 1% of a core | same; about 1% | 73 to 131 fps max; about 1% |
| HEVC hardware | 445 to 465 fps max; about 1% | same; about 2% | 129 to 140 fps max; about 1% |
| low-latency (either codec) | about 240 to 250 fps max; about 3% | about 5% | about 70 fps max; about 2% |
| H.264 software | about 170 to 190 fps max; about 90% of a core | about 160% | about 39 fps max; about 330%; the 3 s paced run took 3.25 s |
| HEVC software | 12 to 20 fps: **cannot do 30** | no | 3 to 4 fps |

- The CPU cost of hardware encoding is negligible at every size tried and does not depend on the
  "realtime" or "quality" preset.
- H.264 hardware with `RealTime = true` tops out at about 279 fps (1080p) and 73 fps (2160p) against
  459 and 131 with `RealTime = false`; HEVC hardware does not show this. [REFUTED, see Verification] So H.264 hardware 2160p60 in
  real-time mode has only about 20% headroom on this chip, and two such streams would not fit. `[V-run]`
  for the numbers, `[I]` for the two-stream conclusion.
- The HEVC software encoder is an offline encoder: 0.4x real time at 1080p30 while using about 6 to 7 cores
  (320 to 540 CPU-ms per frame at 12 to 20 fps). Its fps figures varied by 2x between runs with machine load (5 to 20
  fps at 1080p).
- One anomaly, not reproduced: in an earlier run under heavier load the h264-sw "quality" paced run
  took 17 s of wall time for 90 frames.

## 7. Limits and errors

Probe: `p7_limits.m`.

### 7.1 Concurrent sessions

```
sessions 32 x h264-hw 1920x1080                               opened=32/32 in 0.80 s; UsingHardwareAcceleratedVideoEncoder true on 32; first failure at index -1: ...; all-alive third frame ok on 32 (first error noErr)
sessions 32 x hevc-hw 1920x1080                               opened=32/32 in 0.68 s; UsingHardwareAcceleratedVideoEncoder true on 32; ... all-alive third frame ok on 32
sessions 16 x h264-hw + 16 x hevc-hw 1920x1080 interleaved    opened=32/32 in 0.67 s; ... all-alive third frame ok on 32
sessions 32 x h264-ll 1920x1080                               opened=32/32 in 0.96 s; UsingHardwareAcceleratedVideoEncoder true on 0; ... all-alive third frame ok on 32
sessions 32 x hevc-ll 1920x1080                               opened=32/32 in 0.76 s; ... all-alive third frame ok on 32
sessions 32 x hevc-hw 3840x2160                               opened=32/32 in 1.20 s; ... all-alive third frame ok on 32
sessions 32 x h264-hw 3840x2160                               opened=32/32 in 1.53 s; ... all-alive third frame ok on 32
```

No limit was reached at the cap of 32 hardware sessions in one process, at 1080p or 2160p, for either
codec or for the low-latency encoders; every session encoded frames while the other 31 were open.
`[V-run]` Creating a session with two encoded frames costs about 20 to 50 ms. Throughput with many
sessions active at once, and limits across several processes, were not measured.

### 7.2 Frame sizes

| Size | h264-hw | hevc-hw | h264-ll | hevc-ll | software |
|---|---|---|---|---|---|
| 0x0, negative | create -12902 | same | same | same | same |
| 1x1 | created; every frame dropped, no error | same | ok | ok | hevc-sw ok; h264-sw callback -50 |
| 2x2, 16x16, 32x32, 64x64 ... | ok | ok | ok | ok | ok |
| odd (17x17, 1279x719, 1281x721, 1920x1081) | ok, **coded size rounded down to even** (16x16, 1278x718, 1280x720, 1920x1080) | same | ok, odd size kept | ok, odd size kept | ok, odd size kept |
| 4096x2304 | ok | ok | ok | ok | ok |
| 4096x4096 | ok | ok | frames dropped, `CompleteFrames` -12902 | ok | created (encode not run) |
| 4098x2160 | **create -12903** with Require; software fallback without | not tried | not tried | not tried | not tried |
| 5120x2880, 7680x4320 | **create -12903** with Require; software fallback without | ok | `CompleteFrames` **-12915**, callback -19354 | ok | created |
| 8192x4320, 8194x4320 | create -12903 | ok | -12915 / -12902 | ok | created |
| 8192x8192 | create -12903 | ok | -12915 / -12902 | `CompleteFrames` -17691, frames dropped | created |
| 8194x8194, 16384x8640 | create -12903 | **create -12903** | -12915 | -12915, callback -19354 | created |

`[V-run]` (`size ...` and `err create: ...` lines of `p7_limits sizes` / `errors`, for example:)

```
size    17x17    | h264-hw: ok coded=16x16 clean=16x16 | h264-sw: ok coded=17x17 clean=17x17 | hevc-hw: ok coded=16x16 clean=16x16 | hevc-sw: ok coded=17x17 clean=17x17 | h264-ll: ok coded=17x17 clean=17x17 | hevc-ll: ok coded=17x17 clean=17x17
size  5120x2880  | h264-hw: create=kVTInvalidSessionErr | ... | hevc-hw: ok coded=5120x2880 clean=5120x2880 | ... | h264-ll: prepare=ok encode=noErr/noErr complete=kVTVideoEncoderNotAvailableNowErr callback=status(-19354) outputs=0 (callbacks=2, with FrameDropped flag=0) | hevc-ll: ok coded=5120x2880 clean=5120x2880
err create: hvc1 RequireHardware at 8192x8192                    -> noErr (encoderID=com.apple.videotoolbox.videoencoder.ave.hevc)
err create: hvc1 RequireHardware at 8194x8194                    -> kVTInvalidSessionErr
```

- H.264 hardware: up to 4096 wide and 4096 high. HEVC hardware: up to 8192x8192 (8194x4320 also
  worked; 8194x8194 did not). [REFUTED, see Verification] Tiny sizes down to 2x2 work on all. `[V-run]`
- The hardware encoders crop odd dimensions by one pixel and report the cropped size in the format
  description, with no clean-aperture extension. The software and low-latency encoders keep odd sizes.
  `[V-run]`
- Software sessions can be *created* at any size tried up to 16384x16384; whether they encode was not
  run above 4096x2304 (too slow for a probe). Untested.

### 7.3 Status codes observed

| Situation | Where it surfaces | Status `[V-run]` |
|---|---|---|
| no encoder for the codec (`av01`, `vp09`, `vp08`, `mp4v`, nonsense), unknown `EncoderID`, encoder ID of another codec, `h263` + Require, bogus GPU registry ID | `Create` | -12908 `kVTCouldNotFindVideoEncoderErr` |
| size outside the hardware range, with Require | `Create` | **-12903 `kVTInvalidSessionErr`** |
| width or height <= 0; low-latency + software-only | `Create` | -12902 `kVTParameterErr` |
| size outside the low-latency encoder's range | `CompleteFrames` and/or callback (create, prepare and `EncodeFrame` all return noErr) | **-12915 `kVTVideoEncoderNotAvailableNowErr`**, -19354 (not in `VTErrors.h`), -12902, -17691 `kVTSessionMalfunctionErr` |
| profile/level too low for the picture (H.264 High 3.0 at 2160p) | hardware: `PrepareToEncodeFrames` -12902 and callback -12902; software: callback **-10386** (not in `VTErrors.h`); `EncodeFrame` returns noErr in both | |
| `BaseLayerFrameRateFraction` other than 0.5 / 1.0 | every callback | -12910 |
| pixel format the encoder cannot convert | callback | -12905 (low-latency), -12902 (hevc-sw) |
| unknown property key | `SetProperty` | -12900 `kVTPropertyNotSupportedErr` |
| unsupported value (string for a number, negative bitrate, bogus profile) | `SetProperty` | hardware: -12900; software: -12902, or accepted (negative bitrate and negative frame rate returned noErr on software) |
| read-only property | `SetProperty` | -12901 (`NumberOfPendingFrames`); -12900 for `UsingHardwareAcceleratedVideoEncoder` and `MaxFrameDelayCount` |
| any call after `VTCompressionSessionInvalidate` | `EncodeFrame`, `SetProperty`, `CompleteFrames` | -12903 (`PrepareToEncodeFrames` returned noErr) |
| repeated / earlier / invalid PTS | nowhere | noErr, frame encoded |
| frame of a different size | nowhere | noErr, frame rescaled |
| `BaseFrameQP` on an encoder without support | nowhere | noErr, ignored |

`[V-run]` (`err create`, `err props`, `err encode`, `err level` lines, for example:)

```
err props h264-hw : unknown key=kVTPropertyNotSupportedErr ; AverageBitRate="abc" (string)=kVTPropertyNotSupportedErr ; AverageBitRate=-5=kVTPropertyNotSupportedErr ; ... set read-only NumberOfPendingFrames=kVTPropertyReadOnlyErr ; ...
err props h264-sw : unknown key=kVTPropertyNotSupportedErr ; AverageBitRate="abc" (string)=kVTParameterErr ; AverageBitRate=-5=noErr ; ...
err encode h264-hw : ... after Invalidate: EncodeFrame=kVTInvalidSessionErr SetProperty=kVTInvalidSessionErr CompleteFrames=kVTInvalidSessionErr Prepare=noErr
err level h264-hw : 3840x2160 with ProfileLevel=H264_High_3_0: set=noErr prepare=kVTParameterErr encode=noErr complete=noErr callback=kVTParameterErr outputs=0 ProfileLevel now=H264_High_3_0
err level h264-sw : 3840x2160 with ProfileLevel=H264_High_3_0: set=noErr prepare=noErr encode=noErr complete=noErr callback=status(-10386) outputs=0 ...
```

What this shows about the codes themselves: `[V-run]`
- The same cause produces different codes on different encoders, and the two codes whose names suggest
  a transient condition (`kVTInvalidSessionErr`, `kVTVideoEncoderNotAvailableNowErr`) were both
  produced by a **permanent** one (unsupported size).
- `EncodeFrame` returned noErr in every failing case above except after invalidation; configuration
  errors arrive later, in the callback or from `CompleteFrames`.
- Neither a real "encoder busy" nor a real session loss could be provoked (no limit at 32 sessions;
  sleep/wake not allowed here). Their codes are therefore `[V-hdr]` only: -12915, -12907
  (`kVTCouldNotCreateInstanceErr`), -12903, -12912 (`kVTVideoEncoderMalfunctionErr`), -17691
  (`VTErrors.h:32-61`).

### 7.4 Mapping to portable classes

| Portable class | VT status | Basis |
|---|---|---|
| **unsupported config** (answer false from `isConfigSupported`, `NotSupportedError` from `configure`) | -12908 at create; -12902 at create or prepare; -12903 **at create**; -12900 / -12902 from a required `SetProperty`; -12910, -12905, -10386, -19354 in a callback before the first successful output | `[V-run]` |
| **not available now: retry** | -12915 or -12907 at create, and only when the same configuration has worked before or passes the host's own size/codec table; retry a bounded number of times, then report unsupported | `[V-hdr]` for the meaning; `[V-run]` that -12915 also means "never" |
| **session lost: recreate, force a key frame, continue** | -12903 from `EncodeFrame` / `CompleteFrames` on a session that had produced output; -12912; -17691 after the first output | `[V-hdr]` + `[I]`; not provoked |
| **fatal** (close the encoder with an error) | anything else, and any of the above once the retry budget is spent | `[I]` |
| **not an error** | callback with noErr, `kVTEncodeInfo_FrameDropped` and no sample buffer: a rate-control drop; the guest's frame simply yields no chunk | `[V-run]` |

Because VideoToolbox validates so little (7.3, last three rows), the host has to reject on its own:
non-increasing timestamps, frames whose size differs from the configured size, per-frame quantizer on
an encoder without `SupportsBaseFrameQP`, and scalability modes other than L1T1 / L1T2.

## 8. Round trip

Probe: `p8_roundtrip.m`. Each case: encode 30 frames at 1280x720 (alpha: 20 at 640x360); keep only the
description atom bytes and, per chunk, the sample bytes, the PTS and the key flag; build new
`CMBlockBuffer`s / `CMSampleBuffer`s from those bytes; decode synchronously with
`VTDecompressionSession`; compare every decoded frame with its source frame. Control: the same decoded
frame against source frame i+2.

### 8.1 The streams are valid

| Case | Luma PSNR min / avg | Chroma min | Control avg | Callback errors, missing frames |
|---|---|---|---|---|
| h264-hw, B-frames | 44.84 / 48.07 dB | 49.23 | 29.20 | 0, 0 |
| h264-sw, B-frames | 48.30 / 52.84 | 52.59 | 29.23 | 0, 0 |
| hevc-hw, B-frames, open GOP | 47.59 / 48.78 | 52.44 | 29.21 | 0, 0 |
| hevc-hw, B-frames, `AllowOpenGOP=false` | 47.59 / 48.38 | 52.44 | 29.20 | 0, 0 |
| hevc-sw, B-frames | 51.60 / 52.80 | 61.91 | 29.23 | 0, 0 |
| h264-ll | 47.52 / 50.87 | 52.17 | 29.22 | 0, 0 |
| hevc-ll | 48.09 / 50.75 | 54.50 | 29.22 | 0, 0 |
| hevc-hw Main10 from P010 (10-bit compare) | 48.36 / 50.11 | 56.77 | 29.24 | 0, 0 |
| hevc-sw Main10 from P010 | 54.37 / 55.78 | 59.83 | 29.26 | 0, 0 |
| HEVC with alpha, hardware (alpha plane) | 49.10 | | | 0, 0 |
| HEVC with alpha, software (alpha plane) | 49.06 | | | 0, 0 |

`[V-run]`, for example:

```
== h264-hw B-frames, colour via session properties (709): 1280x720 30 frames, source 420v, reorder=1 ==
  encoder format description: subtype=avc1 primaries=ITU_R_709_2 transfer=ITU_R_709_2 matrix=ITU_R_709_2 FullRangeVideo=0 ... ; avcC=34 bytes ; 30 chunks, 183155 bytes
  [A description bytes only] decode: firstDecodeFrameErr=noErr callbacks=30 callbackErrors=0 (first noErr) framesMissing=0 outputFormat=420v ; emitted in display order=0 (first 16 pts indexes: 0 4 2 1 3 8 6 5 7 10 9 12 11 13 14 15 )
         PSNR over 30 frames: luma min 44.84 avg 48.07 dB, chroma min 49.23 dB ; control (decoded i vs source i+2): avg 29.20 dB
```

- Every frame decodes, matches its own source at 45 dB or better and the wrong source at 29 dB, so the
  chunk bytes, the description bytes and the PTS-to-frame association are all right, including for
  B-frame and open-GOP streams. `[V-run]`
- The decoder returned frames in decode order (`emitted in display order=0`) for the B-frame streams,
  as apple.md 2.3 says. `[V-run]`

### 8.2 Colour

Four ways to build the decoder's format description from what the encoder produced:
A = `CMVideoFormatDescriptionCreate` + the `avcC`/`hvcC` atom only; B = the encoder's own format
description; C = `CMVideoFormatDescriptionCreateFromH264ParameterSets` /
`...FromHEVCParameterSets` over the parameter sets; D = A plus colour / range / alpha / HDR extensions
copied in by the host. What the decoded `CVPixelBuffer` carries: `[V-run]`

| Encoded with | A (atom only) | B | C (from parameter sets) | D (atom + host extensions) |
|---|---|---|---|---|
| BT.709 session properties | 709 / 709 / 709 | 709 | 709 | 709 |
| nothing | 709 / 709 / 709 (a default) | same | same | same |
| BT.2020 + PQ + MDCV + CLL, hevc-hw | **709 / 709 / 709; no HDR blobs; native output `p420`** | 2020 / PQ / 2020 + MDCV + CLL; native `&xv0` | 2020 / PQ / 2020, **no MDCV / CLL** | 2020 / PQ / 2020 + MDCV + CLL |
| same, hevc-sw | 709 / 709 / 709 | all | all (SEI is in the record) | all |
| `muxa` (640x360) | **SMPTE-C / 709 / 601**, alpha lost, native `420f` | 709, alpha, native `v0a8` | 709, alpha (`ContainsAlphaChannel=1` derived from the sets) | 709, alpha |
| full-range source | output format `420f` | `420f` | `420f` | `420f` |

```
== hevc-hw Main10, P010 source, BT.2020 PQ + MDCV + CLL ...
  [A description bytes only] native decoder output (no pixel format requested): p420 iosurface=YES usingHW=1
         decoded buffer attachments: primaries=ITU_R_709_2 transfer=ITU_R_709_2 matrix=ITU_R_709_2
  [B encoder's format description] native decoder output (no pixel format requested): &xv0 iosurface=YES usingHW=1
         decoded buffer attachments: primaries=ITU_R_2020 transfer=SMPTE_ST_2084_PQ matrix=ITU_R_2020 MDCV(24 bytes)=101112131415161718191a1b1c1d1e1f2021222324252627 CLL(4 bytes)=03e80190
  [C] format description built from parameter sets: subtype=hvc1 primaries=ITU_R_2020 transfer=SMPTE_ST_2084_PQ matrix=ITU_R_2020 FullRangeVideo=0 ContainsAlphaChannel=(null)
         decoded buffer attachments: primaries=ITU_R_2020 transfer=SMPTE_ST_2084_PQ matrix=ITU_R_2020
  [D description bytes + host-supplied extensions] ...
         decoded buffer attachments: primaries=ITU_R_2020 transfer=SMPTE_ST_2084_PQ matrix=ITU_R_2020 MDCV(24 bytes)=1011...2627 CLL(4 bytes)=03e80190
== HEVC with alpha hw ('muxa'), BGRA source ...
  [A description bytes only] native decoder output (no pixel format requested): 420f iosurface=YES usingHW=1
         alpha plane PSNR over 20 frames: min 7.74 dB
         decoded buffer attachments: primaries=SMPTE_C transfer=ITU_R_709_2 matrix=ITU_R_601_4
  [B encoder's format description] native decoder output (no pixel format requested): v0a8 iosurface=YES usingHW=1
         alpha plane PSNR over 20 frames: min 49.10 dB
```

- **Colour attachments round-trip** (primaries, transfer, matrix, range, and the 24-byte and 4-byte
  HDR blobs byte for byte) when the decoder's format description carries them as extensions (B, D).
  `[V-run]`
- **They do not round-trip through the atom alone.** With only `avcC`/`hvcC` in
  `SampleDescriptionExtensionAtoms`, VideoToolbox ignored the colour description that is present in
  the SPS and labelled the frames with a guess: BT.709 at 1280x720, SMPTE-C / BT.601 at 640x360. A
  BT.2020 PQ stream came out labelled BT.709. Only the range bit was honoured. `[V-run]`
- `CMVideoFormatDescriptionCreateFrom...ParameterSets` does parse the VUI (and the alpha layer) into
  extensions, so path C recovers primaries / transfer / matrix / range / alpha, but not the HDR blobs
  of the hardware encoder, which are in no bitstream structure (2.5). `[V-run]`
- The decoder's native output format depends on the same extensions (`p420` against `&xv0`; `420f`
  against `v0a8`). `[V-run]`

### 8.3 Alpha

With the atom alone the alpha layer is not decoded (7.74 dB, output format `420f`); with
`ContainsAlphaChannel` present (B, C, D) it is (49 dB, output `v0a8`). `[V-run]`

## Implications for the wasmer-media design

1. **CONFIRMS apple.md section 3 / implication 18: the Apple encoder scope is H.264 and HEVC (plus HEVC
   with alpha).** No AV1, VP9 or VP8 encoder is listed and creation fails with -12908 (1.1, 1.2). [REFUTED, see Verification]
   `isConfigSupported` must answer false for those codecs on Apple unless the host bundles a software
   encoder.
2. **EXTENDS: there are three encoder families per codec, with different feature sets, and the host
   must choose one at `configure` time.** Ordinary hardware (`ave`), software, and low-latency
   (`rtvc`, not in the encoder list, selected only by `EnableLowLatencyRateControl`) (1.1, 1.3). A
   fixed mapping, from the table in section 3:
   - `bitrateMode: "quantizer"`, `scalabilityMode: "L1T2"`: low-latency encoder only.
   - `bitrateMode: "constant"`: ordinary hardware encoder only. B-frames (`latencyMode: "quality"`):
     ordinary hardware or software, never low-latency.
   - `latencyMode: "realtime"` with neither of the above: either works; the ordinary hardware encoder
     with `AllowFrameReordering = false` is as fast to first output (about 1.5 ms) and uses less than
     half the CPU of the low-latency one (5.1, 6).
   - Combinations that need both families (`"constant"` + L1T2, `"quantizer"` + `"quality"`) are
     unsupported.
3. **CORRECTS apple.md's `latencyMode: "realtime"` row: drop `MaxFrameDelayCount`.** It cannot be set
   on any encoder here (3.4). The realtime recipe is `RealTime = true` + `AllowFrameReordering = false`
   (+ `PrioritizeEncodingSpeedOverQuality` on hardware). Refuse `prefer-software` + `realtime` for
   H.264: the software encoder holds 14 frames whatever is set (5.1). [REFUTED, see Verification]
4. **CORRECTS apple.md's quantizer row.** `BaseFrameQP` is silently ignored by the ordinary hardware
   and software encoders; `SupportsBaseFrameQP` is true only on the low-latency ones (3.3). The host
   must read that property and reject quantizer mode otherwise; it cannot rely on an error.
5. **EXTENDS apple.md's scalability row.** `BaseLayerFrameRateFraction = 0.5` gives a verified L1T2 on
   the low-latency encoders for both codecs; any other fraction makes every frame fail with -12910, so
   L1T3 must be reported unsupported (3.6). The chunk record needs a `temporalLayerId` (0 or 1), set
   from `IsDependedOnByOthers == false` on H.264 and from the NAL header on HEVC (2.3); the
   low-latency encoders' own `TemporalID` attachment is undocumented and should not be relied on.
6. **CONFIRMS and makes precise apple.md's `[I]` on output format.** The chunk is 4-byte
   length-prefixed NAL units with parameter sets out of band; the `description` for the
   `decoderConfig` event is the `avcC` / `hvcC` payload already sitting in the format description's
   `SampleDescriptionExtensionAtoms` (2.1, 2.2). No host-side record building is needed. Annex B output
   (`avc.format: "annexb"`) is a host conversion: prefix swap plus parameter sets before key frames.
7. **EXTENDS: define `key` as "NotSync absent or false".** Hardware key frames have no `NotSync` key,
   HEVC software key frames have it set to false (2.3).
8. **EXTENDS: set `AllowOpenGOP = false` on HEVC whenever frame reordering is on.** Otherwise a "key"
   chunk can be a CRA followed by frames that need the previous GOP, which breaks the WebCodecs meaning
   of a key chunk (2.4, 3.9). Expect the key interval to shift (12 requested, 9 produced).
9. **EXTENDS: chunks are emitted in decode order and carry only the PTS.** The DTS is absent on the
   hardware encoders without reordering and is not offset when present (PTS < DTS occurs) (2.4); do
   not put it in the ABI. Return the guest's frame identity through `sourceFrameRefcon` (2.4).
10. **CORRECTS apple.md implication 1 (decoder side) and EXTENDS the `colorSpace` row.** Three facts
    (2.5, 8.2):
    - The encoder writes colour into the bitstream and the format description only from the
      `ColorPrimaries` / `TransferFunction` / `YCbCrMatrix` session properties. The host must always
      set them from the config (or from the first frame's colour space) and must not expect source
      buffer attachments to carry over.
    - A decoder given only the atom labels BT.2020 PQ video as BT.709 and loses HEVC alpha. "The
      `description` is exactly the input of `CMVideoFormatDescriptionCreate` + atoms" is true for
      decodability and false for colour and alpha. The decode host must either build the format
      description with `CMVideoFormatDescriptionCreateFrom{H264,HEVC}ParameterSets` or add the
      extensions itself from `VideoDecoderConfig.colorSpace` and an alpha flag.
    - HDR static metadata from the hardware HEVC encoder exists only as format description extensions.
      The `decoderConfig` event therefore has to carry mastering-display (24 bytes) and
      content-light-level (4 bytes) blobs as explicit fields next to `colorSpace`; they cannot be
      recovered from `description`.
11. **EXTENDS: mid-session changes.** `bitrate` and `framerate` map to `VTSessionSetProperty` between
    frames, with no flush, no key frame and no new `decoderConfig` (3.8). `width`/`height`, codec,
    profile, the encoder family and (on hardware) the QP limits need a new session; the host must do
    drain, recreate, force a key frame, emit a new `decoderConfig`. The host must also compare each
    frame's size with the configured size itself, because VideoToolbox silently rescales (3.8).
12. **EXTENDS: `flush()` is `VTCompressionSessionCompleteFrames(kCMTimeInvalid)`.** It returns after
    all callbacks have returned, [UNSUPPORTED, see Verification] does not force a key frame, and the session stays usable (5.2). No
    need to emulate it. A numeric timestamp does not give a partial flush.
13. **EXTENDS: back-pressure design.** `EncodeFrame` blocks the calling thread when 4 to 17 frames are
    in flight and for the whole encode on the HEVC software encoder, and a slow output callback blocks
    the submitter (5.3). So: call `EncodeFrame` from a host worker thread, never from the thread that
    runs the guest; keep the output callback to "retain the sample buffer and enqueue"; expose
    `encodeQueueSize` from the host's own queue (it equals `NumberOfPendingFrames` plus the host
    queue). VideoToolbox never drops a late frame, so any "drop when behind" policy for realtime mode
    belongs to the host or the guest.
14. **EXTENDS: input contract.** NV12 (video or full range) in an IOSurface is the zero-conversion
    input for every encoder; P010 only for HEVC; BGRA always converts (about 5x the caller CPU from an
    IOSurface, 20x from guest memory, still small in absolute terms) (4.1, 4.2). The API should accept
    a frame handle (decoder output, or a buffer from the session's own pool obtained with
    `VTCompressionSessionGetPixelBufferPool`) and treat guest-memory planes as the fallback.
    `PixelBufferPoolIsShared` tells the host at configure time whether a given source format converts.
15. **EXTENDS: `hardwareAcceleration` reporting.** Report from `kVTCompressionPropertyKey_EncoderID`,
    not from `UsingHardwareAcceleratedVideoEncoder`, which is unsupported on software and low-latency
    sessions. `no-preference` must not be a NULL specification if the answer matters: it silently
    falls back to software above 4096 pixels for H.264 (3.5, 7.2). `prefer-software` cannot be combined
    with the low-latency family (-12902).
16. **CORRECTS apple.md implication 18 on retry.** "`kVTVideoEncoderNotAvailableNowErr`: retry" is not
    safe as stated: that code and `kVTInvalidSessionErr` were both produced by a permanently
    unsupported frame size, and no real contention appeared at 32 concurrent hardware sessions (7.1,
    7.3). Use the class table in 7.4: treat creation-time failures as unsupported unless the host's
    own table says the configuration is valid, bound any retry, and expect configuration errors to
    arrive asynchronously (callback or `CompleteFrames`), not from `EncodeFrame`.
17. **EXTENDS: host-side limits table for `isConfigSupported`.** H.264 hardware up to 4096x4096, HEVC
    hardware up to 8192x8192, [REFUTED, see Verification] low-latency H.264 at least 4096x2304 (4096x4096 fails); even dimensions on hardware (odd ones
    are cropped by one pixel, so report the cropped `codedWidth`/`codedHeight` in `decoderConfig`);
    minimum useful size 2x2 (7.2). These numbers are for this chip; the mechanism to learn them
    elsewhere is to create a session with `RequireHardware` and read the first output's format
    description.
18. **EXTENDS: software encoders are a poor fallback.** The HEVC software encoder cannot reach 30 fps
    at 1080p on an M5 Max; the H.264 software encoder costs about one core at 1080p30 and adds 14
    frames of delay (5.1, 6). [REFUTED, see Verification] `prefer-software` for HEVC should be reported as not real-time capable,
    and "no hardware" should lead the guest to H.264.
19. **CONFIRMS apple.md section 9 and EXTENDS it for encode.** Encoding runs in
    `VTEncoderXPCService`, visibly for software and by CPU attribution for hardware (6). An embedder
    that sandboxes the media host must allow that service, and per-guest CPU accounting in the host
    will not see software-encode time.
20. **EXTENDS: constant bitrate has a visible artefact.** CBR pads with filler NAL units (types 12 and
    38) inside the chunks (3.2). Either document that chunks may contain filler data or strip it in the
    host; stripping changes the bitrate the guest asked for.

## Still open

1. Real session loss and real resource exhaustion on the encoder (sleep/wake, GPU or display change,
   memory pressure, many processes): not provoked here, so the "session lost" and "retry" rows of 7.4
   rest on header text and inference.
2. Whether the low-latency (`rtvc`) encoders always run on the hardware engine: inferred from
   `RequireHardware` succeeding and from CPU cost, never stated by the session.
3. Other Apple chips and OS versions: every limit, latency and in-flight bound above is from one M5 Max
   on macOS 27.0. In particular the size limits, the absence of a session limit, the availability of
   HEVC low-latency and of `ConstantBitRate` on hardware need checking on M1/M2 and on iOS.
4. Three-layer temporal scalability: the public key only gives two layers here. The dictionaries list a
   private `NumberOfTemporalLayers`; setting it alone changed nothing, and it should not be used.
5. `ConstantQualityFactor` (macOS 27) had no effect when set alone; `SupportedPresetDictionaries` was
   not dumped; which of `AverageBitRate` and `ConstantBitRate` wins when both are set was not measured.
6. `DataRateLimits` on the low-latency and H.264 software encoders: accepted, no effect in a 3 s clip.
   A longer clip or a smaller window may behave differently.
7. Does the format description change within a session in any situation (for example a mid-session
   `ProfileLevel` or colour change)? Only bitrate and frame rate changes were tried; neither changed it.
8. The one burst run in which `CompleteFrames` returned with 117 of 120 callbacks recorded (5.2).
9. Software encoders above 4096x2304 (created, not encoded) and many simultaneously *active* hardware
   sessions (only opened and exercised one frame at a time): untested.
10. Direct hand-off of a `VTDecompressionSession` output buffer, and of a `wgpu` texture's IOSurface, to
    the encoder: argued from matching formats (4.2), not run.
11. Whether the low-latency HEVC encoder can produce a 10-bit stream (it lists `x420` as an input
    format and accepts any `ProfileLevel` string; the output bit depth was not checked).
12. Quality at equal bitrate between the families (ordinary hardware, low-latency, software) on real
    content: the synthetic content here does not support such a comparison.
13. Throughput figures were taken on a loaded machine; a quiet-machine rerun of `p6_throughput` would
    tighten the software numbers.

## Verification (independent pass)

Done 2026-11-11 on the same machine (macOS 27.0 build 26A428, Apple M5 Max) by a second reviewer whose
brief was to refute. Everything tagged `[V-run]` in this section was observed here, on this OS and this
chip only. The text above was not changed except for thirteen inserted markers
(`[REFUTED, see Verification]` / `[UNSUPPORTED, see Verification]`).

### V.0 What was run

`P` = the probes directory of section 0. `W` =
`$SCRATCH/vt/verify-encode`
(binaries and all `*.out` files; outside the repository, not permanent).

```
$P/build.sh $W          # 8 probes, no warnings, exit 0
$W/runall.sh            # the 23 invocations of section 0, one after another; every one exit 0, longest 72 s (flushrace)
```

Extra probes written for this pass (sources and outputs in `$W/extra/`, built with the same clang line plus
`-I $P` so that they reuse `vtcommon.h` / `spsparse.h`; each run took under 20 s, opened one session at a
time and left no process running):

| Probe | Question |
|---|---|
| `x_extra av1`, `x_av1enc`, `x_av1obu` | can the AV1 software encoder be reached, and what does it produce |
| `x_extra swdelay`, `x_swbase` | does the H.264 software encoder always hold 14 frames |
| `x_extra sizes` | shape of the hardware size limits |
| `x_extra fps` | rate control: timestamps or `ExpectedFrameRate` |
| `x_extra flushkey` | key frame after `CompleteFrames`, all six encoders |
| `x_extra sps` | `pic_order_cnt_type` of the H.264 streams |
| `x_extra llprofile` | profile and bit depth actually produced by the low-latency encoders |
| `x_extra colourA` | atom-only decode of H.264 streams whose colour is not the default guess |
| `x_extra rescale`, `x_extra oddcrop` | scaled or cropped: decoded pixels, not just dimensions |
| `x_extra serial` | number of output callbacks in flight at once |
| `x_drop` | drop every `IsDependedOnByOthers = false` chunk, decode the rest |
| `x_hdrsei` | SEI 137 / 144 in every chunk; source-buffer colour attachments on all six encoders |
| `x_xpc` | does a hardware-only session start a `VTEncoderXPCService` instance |

Other verification agents were using VideoToolbox on the machine during part of this pass (load average
4 to 14 during the timed runs, lower than in the original run). Timing figures below carry that caveat.

### V.1 Reproduction, probe by probe

| Probe | Result |
|---|---|
| `p1_inventory full` | **Reproduced.** 27 entries, same six selected encoder IDs, 140 / 71 / 169 / 91 / 114 / 114 properties, every cell of the 1.3 matrix, `MaxFrameDelayCount [ReadOnly]` on both `ave` encoders, all `CREATE` lines. (The saved original `.out` is from a run without `full`; the non-dump lines are identical.) |
| `p2_output` | **Reproduced.** Identical except the timing-dependent "outputs seen when EncodeFrame(i) returned" lines. Checked by script over all 128 `OUT` lines: one sample per buffer, contiguous, 4-byte lengths tile exactly, no parameter-set NAL unit (H.264 types 7/8, HEVC 32/33/34) and no access unit delimiter (H.264 type 9, HEVC 35) in any sample; `IsDependedOnByOthers == false` coincides with `nal_ref_idc == 0` on all 64 H.264 frames; DTS invalid on exactly the two hardware `reorder=0` runs. |
| `p3_config` (4 invocations) | **Reproduced.** 264 of 265 distinct output lines are byte-identical to the original. The one difference: `ConstantQualityFactor=0.8` on h264-hw gave 1613 kbit/s here against the quoted 1595 (0.3 gave 1613 in both), which if anything strengthens "no effect". |
| `p4_input attrs` | **Reproduced**, byte-identical. |
| `p4_input cost` | **Partly.** Caller CPU for BGRA on the hardware encoders reproduces (IOSurface 0.41 to 0.55 ms, memory 1.53 to 1.62 ms). The NV12 baseline was 0.14 ms here against 0.08, so the "5x / 20x" ratios were 3x / 11x; within the 0.3 ms noise the report states. Hardware fps in this `RealTime = true` test was not stable: h264-hw 276 / 151 / 141 / 196 / 278 / 256 / 246 fps over the seven inputs against a constant 276 to 280 in the original. |
| `p5 latency`, `complete`, `thread`, `overload` | **Reproduced** (h264-ll `held max` 1 here, 2 in the report). |
| `p5 burst` | **Reproduced.** In-flight maxima 15 / 8 / 4 / 17 were identical in this run and in all three original runs. The 117-of-120 anomaly did not recur. |
| `p5 flushrace` (3 invocations) | **Reproduced.** 48 of 48 runs: all callbacks finished when `CompleteFrames` returned. |
| `p6_throughput` | **Hardware "quality" rows reproduced within 3%; hardware "realtime" rows and the CPU percentages did not; software rows moved as the report warns** (2160p h264-sw "quality" 52.2 fps here, 12.6 there). See V.3 item 3 and V.4 item 1. |
| `p7_limits sizes`, `errors` | **Reproduced**, byte-identical. |
| `p7_limits sessions` | **Reproduced** (32/32 on all seven runs, hardware property true on 32 for the `ave` runs; open times 0.59 to 1.57 s). |
| `p8_roundtrip` | **Reproduced**, byte-identical output (every PSNR figure, every attachment line). |

### V.2 Do the probes measure what the report says

Checked in the sources. Sound: "presentation order" compares the PTS read from each output sample buffer
(`p2_output.m:98`); B-frames are shown three ways (reordered `src` column, PTS < DTS, `nal_ref_idc`);
`UsingHardwareAcceleratedVideoEncoder` and `EncoderID` are read back from the session, not assumed; CPU is
measured from after the warm-up frames to after `CompleteFrames`; the PSNR comparison has a control
(decoded frame against source i+2, 29 dB against 45 dB or more) and is done on the 10-bit values for P010;
the flush-race count is taken after the callback's sleep, so it does count *finished* callbacks.

Weak, where the conclusion was nevertheless confirmed by an extra probe (no marker inserted):

1. **Mid-session frame rate (3.8).** `p3_config.m:401-403` changes `ExpectedFrameRate` and the timestamp spacing
   in the same step, so "rate control follows the presentation timestamps" did not follow from it. Separated
   here, it holds, and `ExpectedFrameRate` alone did nothing: `[V-run]`
   ```
   fps h264-hw  A: timestamps 30->15 fps, ExpectedFrameRate left at 30     set=- bytes/frame src20-59=8141 src80-119=16068 ratio=1.97 (dropped=0)
   fps h264-hw  B: ExpectedFrameRate 30->15, timestamps stay 30 fps        set=noErr bytes/frame src20-59=8141 src80-119=8446 ratio=1.04 (dropped=0)
   fps h264-hw  D: neither (control)                                       set=- bytes/frame src20-59=8141 src80-119=8446 ratio=1.04 (dropped=0)
   ```
   Same pattern on hevc-hw (1.90 / 0.94 / 0.94), h264-ll (2.08 / 1.08 / 1.06), hevc-ll (1.89 / 0.95 / 0.93),
   h264-sw (2.02 / 1.02 / 1.02). hevc-sw not run.
2. **"Silently scaled" (3.8)** rested on output dimensions only. Decoded pixels confirm scaling on all six: a
   640x360 frame (left half luma 50, right half 200) given to a 1280x720 session decodes as
   `(160,100)=50 (500,100)=50 (800,100)=200 (1100,100)=200`, same on row 600. `[V-run]`
3. **"Crop odd dimensions by one pixel" (7.2)** rested on dimensions only. Confirmed as a crop, not a scale, on
   both hardware encoders (8-pixel stripes stay aligned to the last column: `x1263=200 x1264=50 x1271=50
   x1272=200 x1279=200`). Side observation: h264-sw and h264-ll, which keep 1281x721, returned `x1280=199` and
   `x1280=200` where the source column is 50, i.e. the last odd column was not the source's. One row sampled;
   mechanism not examined. `[V-run]`
4. **"One at a time" (5.4)** rested on callback start times being non-decreasing, which does not exclude
   overlap. Counted directly: maximum callbacks in flight was 1 in all 18 runs (six encoders, reordering on
   and off, 640x360 and 1080p, callback sleeping 4 ms), including h264-sw, which used 3 different threads.
   `[V-run]`
5. **"A decoder cannot learn 'no reordering'" (2.5)** was argued from the missing `bitstream_restriction`
   alone. It also cannot learn it from the POC type: `sps h264-hw reorder=0 RealTime=1:
   pic_order_cnt_type=0 max_num_ref_frames=1 | ... vui=0` (type 0 in all seven H.264 cases tried). `[V-run]`
6. **Atom-only colour (8.2)** was claimed for `avcC` and `hvcC`, but every H.264 case in `p8` was BT.709 at
   720p, which is also the guess. With a discriminating stream it holds for H.264 from all three families:
   ```
   colourA h264-hw 1280x720 420v, session BT.2020 / PQ / 2020 (set failures=0)
      bitstream SPS: ... colour_description=1 (primaries=9 transfer=16 matrix=9) ...
      [A atom only, no pixel format requested] decode=noErr output format=420v attachments: primaries=ITU_R_709_2 transfer=ITU_R_709_2 matrix=ITU_R_709_2
      [B encoder's format description, no pixel format requested] decode=noErr output format=420v attachments: primaries=ITU_R_2020 transfer=SMPTE_ST_2084_PQ matrix=ITU_R_2020
   colourA h264-hw 640x360 420v, session 709 / 709 / 709 (set failures=0)
      [A atom only, no pixel format requested] decode=noErr output format=420v attachments: primaries=SMPTE_C transfer=ITU_R_709_2 matrix=ITU_R_601_4
   ```
   "Only the range bit was honoured" also holds when no output pixel format is requested (`420f` out for a
   full-range stream on path A); in `p8` the compared decoder had been asked for the source format. `[V-run]`
7. **"Not a key frame on any encoder" after a flush (5.2)** was run on four encoders with reordering on. All
   ten combinations (six encoders, reordering off, and on where it exists), three mid-stream flushes each:
   `key frames at src=[0 ]`, 40 outputs. `[V-run]`
8. **`droppable = IsDependedOnByOthers == false` (2.6)** was never exercised, and on HEVC hardware those frames
   carry NAL type 1 (`TRAIL_R`), so the bitstream does not say they are disposable. Dropping every such chunk
   and decoding the rest worked in all nine configurations tried (both hardware encoders with their default
   alternating pattern, `BaseLayerFrameRate`, both low-latency L1T2 streams, four B-frame streams): no decode
   error, luma PSNR 45.8 dB or better. Control, one chunk *not* so marked removed: H.264 decodes **without any
   error** at 14 to 18 dB; HEVC reports -12909 for every later frame. `[V-run]`
   ```
   drop hevc-hw noReorder (default alternating non-ref P)    set failures=0 pattern=KpPpPpPpPpPpPpPpPpPpPpPpPpPpPpPp
      [all IsDependedOnByOthers=false chunks dropped]                fed=16 decodeFrame firstErr=noErr callbackErrors=0 (first noErr) framesMissing=0  luma PSNR min 48.84 avg 51.02 dB, frames below 35 dB: 0
      [control: one chunk NOT marked droppable dropped]              fed=31 decodeFrame firstErr=noErr callbackErrors=29 (first kVTVideoDecoderBadDataErr) framesMissing=29 ...
   drop h264-ll BaseLayerFrameRateFraction=0.5               set failures=0 pattern=KpPpPpPpPpPpPpPpPpPpPpPpPpPpPpPp
      [control: one chunk NOT marked droppable dropped]              fed=31 decodeFrame firstErr=noErr callbackErrors=0 (first noErr) framesMissing=0  luma PSNR min 18.10 avg 20.70 dB, frames below 35 dB: 29
   ```
9. **HDR metadata and source attachments (2.5)** were checked on the first chunk only, with a SEI walker the
   report itself calls faulty, and source attachments on the two hardware encoders only. With a correct walker
   over all 16 chunks (2 key frames): hevc-hw and hevc-ll carry no SEI 137 / 144 in any chunk and none in
   `hvcC`, also with `HDRMetadataInsertionMode = Auto` set explicitly; hevc-sw carries both in each key chunk
   and in the record. Colour attachments on the source buffers were ignored by all six encoders. `[V-run]`
10. **XPC service (6).** A hardware-only session does start a service instance for the process, at session
    creation, and all later sessions share it: `xpc at start ... instances=0` then `xpc after creating h264-hw
    session (no frames yet) instances=1 (pids: 23797)`, still one instance and the same pid after hevc-hw,
    h264-ll and h264-sw sessions. `[V-run]`

### V.3 Refuted

1. **"No public call reaches [the AV1 software encoder]" (1.2); "creation fails with -12908" (implication 1).**
   Creation fails only when the specification does not name the encoder. The bundle's `Info.plist` declares
   `CMClassImplementationID = com.apple.videotoolbox.videoencoder.av1.sw`, and passing that string as
   `kVTVideoEncoderSpecification_EncoderID` (a public key) creates a working session: `[V-run]`
   ```
   av1 create codec=av01 EncoderID=com.apple.videotoolbox.videoencoder.av1.sw -> noErr encoderID=com.apple.videotoolbox.videoencoder.av1.sw
   av1enc create 640x360 -> noErr ; property set failures=2          (AverageBitRate and AllowFrameReordering: kVTPropertyNotSupportedErr)
   av1enc prepare=noErr encode firstErr=noErr complete=noErr ; callbacks=30 outputs=30 errors=0 (first noErr) ; 153154 bytes = 1225 kbps ; 185.4 fps ; cpu-ms/frame self=0.15 xpc=11.62 ; pattern=KKKKKKKKKKKKKKKKKKKKKKKKKKKKKK ; output in presentation order=1
   av1enc format description: subtype=av01 640x360 extension keys=[BitsPerComponent ... SampleDescriptionExtensionAtoms ...]
   av1enc atom av1C = 17 bytes: 81010c000a0b0000000cc4ff673ffe0010
   av1enc decode: decodeFrame firstErr=noErr callbacks=30 callbackErrors=0 (first noErr) framesMissing=0 usingHWDecoder=1 ; luma PSNR over 30 frames min 48.45 avg 48.50 dB ; control (decoded i vs source i+2) avg 24.14 dB
   av1obu [MaxKeyFrameInterval=600 RealTime=true ExpectedFrameRate=30]
      OBUs per sample (T temporal delimiter, S sequence header, F frame): TSF(KEY) TSF(KEY) TSF(KEY) ... (12 of 12)
   ```
   **Correction.** On this machine a software AV1 encoder is reachable through `VTCompressionSession`. It is
   **intra-only** (every frame is a key frame under every setting tried: `MaxKeyFrameInterval = 600`,
   `RealTime` on and off; `AllowTemporalCompression` and `MaxKeyFrameIntervalDuration` are unsupported), has
   **no bitrate control** (`AverageBitRate`, `DataRateLimits`, `ConstantBitRate`, `VariableBitRate` all
   -12900; only `Quality`, which moved 12 frames from 6.7 kB at 0.2 to 109 kB at 0.9), 57 supported
   properties, a 17-byte `av1C` atom, and ran at 115 to 185 fps at 640x360 and 17.9 fps at 1080p (212 CPU-ms
   per frame in the service). It is absent from `VTCopyVideoEncoderList` and its ID is documented nowhere, so
   relying on it is `[I]` unwise, and answering false for AV1 *video* encoding remains the sensible design
   outcome; but the reason is "intra-only, quality-only, unlisted", not "unreachable". No VP9 or VP8 encoder
   is declared by any bundle in `/System/Library/Video/Plug-Ins` (`[V-run]`, plist scan), so that part stands.
2. **"The software H.264 encoder cannot be made low-delay"; "holds 14 frames whatever is set" (5.1, table in
   5.1, implications 3 and 18).** The 14-frame hold belongs to the High and Main profiles. With
   `ProfileLevel = H264_Baseline_AutoLevel` the same encoder emits each frame immediately: `[V-run]`
   ```
   swbase h264-sw  640x360  RealTime=1 ProfileLevel=(none: High)             set=noErr -> avcC profile_idc=100 constraint=0x00 ; out before Complete=31/45 held max=14 at-end=14 ; lat ms min/avg/max=431.1/437.4/442.1 ...
   swbase h264-sw  640x360  RealTime=1 ProfileLevel=H264_Main_AutoLevel      set=noErr -> avcC profile_idc=77 constraint=0x40 ; out before Complete=31/45 held max=14 at-end=14 ; lat ms min/avg/max=432.9/437.4/442.6 ...
   swbase h264-sw  640x360  RealTime=1 ProfileLevel=H264_Baseline_AutoLevel  set=noErr -> avcC profile_idc=66 constraint=0xe0 ; out before Complete=44/45 held max=1 at-end=1 ; lat ms min/avg/max=1.7/3.7/14.0 ...
   swbase h264-sw 1280x720  RealTime=1 ProfileLevel=H264_Baseline_AutoLevel  set=noErr -> avcC profile_idc=66 constraint=0xe0 ; out before Complete=45/45 held max=0 at-end=0 ; lat ms min/avg/max=4.0/7.7/20.6 ...
   swbase h264-sw 1920x1080 RealTime=1 ProfileLevel=H264_Baseline_AutoLevel  set=noErr -> avcC profile_idc=66 constraint=0xe0 ; out before Complete=44/45 held max=2 at-end=1 ; lat ms min/avg/max=6.6/9.1/40.6 ...
   ```
   The hold is independent of size (13 to 14 at 320x180, 640x360, 1280x720, 1920x1080) and of
   `MaximizePowerEfficiency`, `AllowTemporalCompression = false`, `MaxKeyFrameInterval = 1`, CAVLC and
   `ExpectedFrameRate = 60`. **Correction.** `prefer-software` + `realtime` for H.264 is serviceable when the
   `codec` string asks for Baseline (the stream comes out with `constraint_set0..2` set, `0xe0`, although
   `H264_ConstrainedBaseline_AutoLevel` itself is rejected with -12902); it should be refused, or reported as
   delayed by 14 frames, only for Main and High.
3. **"HEVC hardware does not show this" (6), i.e. that `RealTime = true` lowers only the H.264 hardware
   throughput.** The report's own burst lines contradict it (`burst hevc-hw RealTime=false submit loop 620 ms`
   against `RealTime=true submit loop 1128 ms`, the same in all four runs including this one: 484 against
   267 fps), and in three runs of `p6_throughput` here the HEVC "realtime" row was well below the "quality"
   row: `[V-run]`
   ```
   1080p30:        h264-hw  realtime 152.5 fps | quality 452.8      hevc-hw  realtime 220.8 | quality 457.4
   1080p30 rerun:  h264-hw  realtime 259.8     | quality 451.3      hevc-hw  realtime 317.0 | quality 457.8
   1080p60:        h264-hw  realtime 236.4     | quality 455.3      hevc-hw  realtime 376.3 | quality 460.2
   2160p30:        h264-hw  realtime  70.6     | quality 130.3      hevc-hw  realtime 128.8 | quality 138.7
   ```
   **Correction.** Both hardware encoders are slower with `RealTime = true` when fed faster than real time,
   and by a varying amount; the original 445 fps for hevc-hw "realtime" was the top of a range that reached
   down to 221 here. The "about 20% headroom at 2160p60" figure for H.264 inherits that uncertainty.
4. **"HEVC hardware: up to 8192x8192" (7.2, implication 17).** The limit is not per dimension. With
   `RequireHardware`, encoder ID `ave.hevc`, `UsingHardwareAcceleratedVideoEncoder = 1`, one frame encoded and
   the coded size read back: `[V-run]`
   ```
   hwsize hvc1 RequireHardware  8192x8194  (67.1 Mpx) create=noErr usingHW=1 ... outputs=1 coded=8192x8194
   hwsize hvc1 RequireHardware 16384x4096  (67.1 Mpx) create=noErr usingHW=1 ... outputs=1 coded=16384x4096
   hwsize hvc1 RequireHardware    64x16384 (1.0 Mpx) create=noErr usingHW=1 ... outputs=1 coded=64x16384
   hwsize hvc1 RequireHardware 11586x5792  (67.1 Mpx) create=noErr usingHW=1 ... outputs=1 coded=11586x5792
   hwsize hvc1 RequireHardware 16386x2160  (35.4 Mpx) create=noErr usingHW=1 prepare=kVTParameterErr encode=noErr complete=noErr callback=kVTParameterErr outputs=0 coded=0x0
   ```
   **Correction.** HEVC hardware here accepts up to 16384 in either dimension subject to a pixel-count limit
   between 67.125 and 67.142 Mpx (8194x8192 works, 8194x8194 does not; the exact rule was not found). A
   "w <= 8192 and h <= 8192" table would wrongly reject sizes such as 16384x2160. Also, a width above 16384 is
   **not** rejected at create with -12903: the session is created and fails at `PrepareToEncodeFrames` and in
   the callback with -12902, which adds a row to 7.3. The H.264 half of the sentence is confirmed and is per
   dimension: 4096x4098, 64x4098 and 4098x64 all fail at create with -12903, 4096x4096 works. `[V-run]`

### V.4 Unsupported as stated

1. **"Hardware-encoder numbers repeated within a few percent across runs" (section 0); "about 1% of a core"
   (table in 6).** True here only for the `RealTime = false` rows (451 to 460 fps at 1080p in four runs
   against 459 to 468). The `RealTime = true` rows moved by up to 2x (V.3 item 3 and the `p4 cost` row of
   V.1). Paced CPU for the hardware encoders was 1.8% to 5.0% of a core here, low-latency 3.0% to 12.4%,
   h264-sw 113% to 192% at 1080p. "Negligible for hardware" stands; the specific percentages do not.
2. **"`ConstantBitRate` works" (3.2, table in 3, implication 2).** What the probe establishes is that the
   property is accepted on the two `ave` encoders and that static content is padded with filler NAL units.
   It does not show a constant rate: on the changing content of the same test both hardware encoders missed
   the 2000 kbit/s target by more in CBR mode than in average-bitrate mode, with no filler at all, and on
   h264-hw the frame sizes also varied more, in a quoted line the text does not discuss: `cbr h264-hw ... ->
   2330 kbps; inter-frame bytes mean=9766 sd=11570 min=174 max=70551; filler NALs=0` against
   `(AverageBitRate 2000k for comparison: 2037 kbps; ... sd=8406 min=260 max=32563)`; hevc-hw: 2278 against
   2106 kbit/s (there the spread was slightly smaller in CBR mode, sd 15115 against 17764). Reproduced identically. Over a 3 s clip this says only
   "accepted, pads when idle"; whether it meets a CBR contract over a longer window is untested.
3. **"The value is a ceiling on average, not a floor" (3.1), tagged `[V-run]`.** It is an inference from one
   easy clip, and the table directly above it shows five of the six encoders above the target on at least one row
   (hevc-sw +21% at 4 Mbit/s, hevc-hw +11% at 1 Mbit/s; only h264-ll stayed below on both). The header's own words are that it is a soft limit that may be
   over- or undershot (`[V-hdr]` `VTCompressionProperties.h:73`). Treat as "soft target".
4. **"`CompleteFrames` returns only after every output callback has returned" (5.2, implication 12), as an
   invariant.** 48 of 48 here and 48 of 48 in the original agree, but the report's own first burst run is a
   counter-example (117 of 120 recorded on return, hevc-hw, `RealTime = false`), disclosed in 5.2 and then
   dropped from implication 12. One unexplained failure in roughly 130 flushes is not grounds for an ABI
   guarantee: the host should count outputs against submissions itself and treat the return of
   `CompleteFrames` as "normally complete".
5. **Minor inaccuracies, no marker.**
   - 2.3: hevc-ll attaches `RequireAcknowledgementToken`; only h264-ll attaches the public
     `RequireLTRAcknowledgementToken` (`p2_output.out`, hevc-ll key frame line). `[V-run]`
   - 4.1: "P010 is native on the HEVC encoders only" does not hold for hevc-ll in the useful sense: it lists
     `x420` but reports `PixelBufferPoolIsShared = 0` for it, and encodes 8-bit from P010 unless Main10 is
     set (V.5 item 3).
   - 4.2: "the low-latency encoders fail those frames ... and hevc-sw" is not what the line shows: outputs rose
     from 4 to 5 on hevc-sw and from 3 to 4 on the low-latency encoders, so one of the two exotic frames was
     encoded each time; which one failed is not identified.
   - 7.2 table: 8194x8194 was tried only for hevc-hw with `RequireHardware`; the other cells of that row are
     the 16384x8640 results.
   - 1.3: "seen in `p7_limits`, first version" cannot be checked from the delivered probes.
   - Implication 8: `AllowOpenGOP` is settable only on the two `ave` encoders (`set AllowOpenGOP = 0 ->
     kVTPropertyNotSupportedErr` on hevc-sw); read it as "on the HEVC hardware encoder".
   - 3.6: the claim that the SPS says `max_sub_layers=2` is not printed by any probe line; it is nevertheless
     visible in the hevc-ll parameter-set bytes of `p2_output` (`PSET[1] ... 420103...`). `[V-run]` by decoding
     those bytes by hand.

### V.5 New facts from this pass that the design should take

1. **AV1 on Apple is "intra-only, quality-only, unlisted", not absent** (V.3 item 1).
2. **Baseline is the low-delay switch for software H.264** (V.3 item 2).
3. **Profile handling on the low-latency encoders** (answers "Still open" 11): `[V-run]`
   ```
   llprofile h264-ll  input=420v ProfileLevel=H264_Baseline_AutoLevel set=noErr readback=H264_Baseline_AutoLevel -> avcC profile_idc=66 constraint=0x00 ...
   llprofile hevc-ll  input=420v ProfileLevel=HEVC_Main10_AutoLevel set=noErr readback=HEVC_Main10_AutoLevel -> hvcC general_profile_idc=1 bitDepthLuma=8 ...
   llprofile hevc-ll  input=x420 ProfileLevel=HEVC_Main10_AutoLevel set=noErr readback=HEVC_Main10_AutoLevel -> hvcC general_profile_idc=2 bitDepthLuma=10 ...
   llprofile hevc-ll  input=x420 ProfileLevel=(none) set=noErr readback=HEVC_Main_AutoLevel -> hvcC general_profile_idc=1 bitDepthLuma=8 ...
   ```
   h264-ll honours Baseline, Constrained Baseline and Main although the header says "Only High profiles"
   (`[V-hdr]` `VTCompressionProperties.h:1204`). hevc-ll produces 10 bits only with Main10 **and** 10-bit
   input, and silently produces 8 bits from P010 otherwise (hevc-hw selects 10 bits by itself, 4.2). The
   `ProfileLevel` read-back is not evidence of what was encoded: read the `hvcC` / `avcC`.
4. **`ExpectedFrameRate` alone does not steer rate control; timestamps and durations do** (V.2 item 1). A
   guest that changes `framerate` without changing its timestamps gets no change.
5. **A missing H.264 reference frame is not reported by the decoder** (V.2 item 8): the round trip decodes at
   14 to 18 dB with `noErr`. This matters to the decode half of the API more than to this report.
6. **Unsupported sizes can surface at three different points** for one encoder family: create (-12903),
   prepare (-12902) and callback (V.3 item 4).

### V.6 Header citations

All 30 cited header locations (every `[V-hdr]` in the text above) were opened at the cited lines; every one
says what the report says:
`VTVideoEncoderList.h:48, 60-66`; `CMFormatDescription.h:260, 1296, 1320`; `CMSampleBuffer.h:1504, 1551`;
`VTCompressionSession.h:63-64, 75-78, 133, 229, 328-331`; `VTErrors.h:32-61` (and :39);
`VTCompressionProperties.h:92, 95-103, 112, 191-198, 205-212, 262-263, 338-339, 341-346, 580, 790, 822,
877-878, 904-906, 1302, 1602, 1616`. -19354 and -10386 are indeed absent from the VideoToolbox headers
(`grep`). None refuted. One header statement the report did not use and that bears on it is quoted in V.5
item 3.

### V.7 The implications against the evidence

| # | Verdict |
|---|---|
| 1 | **Corrected.** VP9 / VP8: solid. AV1: reachable, intra-only, no bitrate control (V.3 item 1). |
| 2 | Solid as a mapping of what is *accepted*. "constant" is unproven as a rate contract (V.4 item 2). "Less than half the CPU of the low-latency one": about half here (2.7 to 3.5% against 5.2 to 5.8% at 1080p30). |
| 3 | First half solid (`MaxFrameDelayCount` -12900 on all six, reproduced). Last sentence **refuted** for Baseline (V.3 item 2). |
| 4 | Solid. |
| 5 | Solid, and strengthened by the drop test (V.2 item 8). |
| 6, 7, 9 | Solid. |
| 8 | Solid for the HEVC hardware encoder; not applicable to hevc-sw (V.4 item 5). |
| 10 | Solid, now also for H.264, for all six encoders on source attachments, and over every chunk for the HDR SEI (V.2 items 6 and 9). |
| 11 | Solid; add that `framerate` acts through timestamps, not through the property (V.5 item 4). Scaling confirmed on pixels. |
| 12 | "No key frame, session stays usable, a numeric timestamp does not give a partial flush": solid on all six. "Returns after all callbacks have returned": **not an invariant** (V.4 item 4). |
| 13 | Solid for 1080p unpaced input (bounds identical in four runs); other sizes untested. Serialization confirmed directly. |
| 14 | Solid in absolute terms (about 0.4 ms and 1.6 ms per 1080p BGRA frame); the ratios depend on a noisy baseline. hevc-ll and P010: see V.4 item 5. |
| 15, 16 | Solid. |
| 17 | H.264 4096x4096 per dimension: solid. HEVC "8192x8192": **refuted** (V.3 item 4). The stated discovery mechanism still works if the host waits for the first output, since the failure may come after create. |
| 18 | HEVC software below real time at 1080p: solid (13 to 24 fps here). "14 frames of delay" for H.264 software: **refuted** for Baseline. "About one core at 1080p30": 113 to 123% here. |
| 19 | Solid, confirmed directly (V.2 item 10). |
| 20 | Solid (filler counts reproduced: 70 and 73 of 90 samples). |

### V.8 Not verified in this pass

- Anything the report lists under "Still open" except item 11.
- Why `RealTime = true` throughput varies between runs; whether it is the load on the machine, the other
  VideoToolbox clients running at the time, or the encoder itself. Untested.
- The exact pixel-count rule of the HEVC hardware limit, and the size limits of the AV1 software encoder.
- The 117-of-120 flush anomaly: not reproduced, not explained.
- hevc-sw in the `fps` and `serial` (1080p) extra probes: skipped for run time.
