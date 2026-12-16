# WebCodecs in depth: model for the codec half of wasmer-media, and browser-host backend

Date: 2026-11-11. Researcher report; no code was changed.

## How to read this

- **[V]** = read in a primary source during this research; the source follows the tag.
- **[I]** = inferred or from memory, not checked. Treat as a lead, not a fact.
- Spec section numbers (§) refer to the dated draft named in "Sources". All browser versions were read on 2026-11-11.

### Sources (short names used below)

| Short | Source | Version read |
|---|---|---|
| WC | https://www.w3.org/TR/webcodecs/ | W3C Working Draft, 9 November 2026 (`WD-webcodecs-20261109`), still Working Draft, not CR |
| REG | https://www.w3.org/TR/webcodecs-codec-registry/ and the per-codec registrations `https://www.w3.org/TR/webcodecs-{avc,hevc,vp8,vp9,av1,aac,opus,flac,mp3,vorbis,pcm}-codec-registration/` | Registry Draft / Group Note Drafts, read 2026-11-11 |
| VFM | https://www.w3.org/TR/webcodecs-video-frame-metadata-registry/ | read 2026-11-11 |
| GPU | https://www.w3.org/TR/webgpu/ | Candidate Recommendation Draft, 15 September 2026 |
| BCD | `https://raw.githubusercontent.com/mdn/browser-compat-data/main/api/{VideoDecoder,AudioDecoder,VideoEncoder,AudioEncoder,ImageDecoder,VideoFrame,AudioData,EncodedVideoChunk,GPUDevice,GPUQueue}.json` | `main` on 2026-11-11 |
| CIU | https://caniuse.com/webcodecs | usage data October 2026 |
| MDN-CS | https://developer.mozilla.org/en-US/docs/Web/API/WebCodecs_API/Codec_selection | last modified 2026-08-12 |
| WK164 | https://webkit.org/blog/13966/webkit-features-in-safari-16-4/ | 2023-03-27 |
| WK170 | https://webkit.org/blog/14445/webkit-features-in-safari-17-0/ | 2023-09-18 |
| WK260 | https://webkit.org/blog/17333/webkit-features-in-safari-26-0/ | 2025-09-15 |
| FX130 | https://www.firefox.com/en-US/firefox/130.0/releasenotes/ | 2024-09-03 |
| CR116 | https://developer.chrome.com/blog/new-in-webgpu-116 | Chrome 116 |
| I2S-GPU | https://groups.google.com/a/chromium.org/g/blink-dev/c/QLCfazM8XLQ | 2023-06-16 |
| #N | `https://github.com/w3c/webcodecs/issues/N` | read 2026-11-11 |
| MB-BUGS | https://convert.remotion.dev/docs/mediabunny/webcodecs-bugs | secondary source: a bug list kept by a WebCodecs library, each entry with a tracker id |
| PLAN | `docs/plans/youtube-playback.md` | this repository |
| WGPU-REF | `$SCRATCH/refs/webgpu` | reference checkout of the sibling project |

Note on method: the spec, the registrations and the WebGPU spec were read as text. Issue threads, blog posts and release notes were read through a summarising fetch tool, so quotes from them are short and the summaries may miss nuance.

---

## 1. Object model and state machines

### 1.1 The objects

| Interface | Role | Exposed in | Source |
|---|---|---|---|
| `VideoDecoder`, `VideoEncoder`, `AudioDecoder`, `AudioEncoder` | The four "codecs". All extend `EventTarget`. | `Window`, `DedicatedWorker`; `SecureContext` | [V] WC §3, §4, §5, §6 IDL |
| `ImageDecoder` | Demuxes and decodes still/animated images; outputs `VideoFrame`. Not an `EventTarget`; promise-based. | same | [V] WC §10.2 |
| `EncodedVideoChunk`, `EncodedAudioChunk` | Immutable encoded access unit: `type`, `timestamp`, `duration`, `byteLength`, `copyTo()`. Serializable, not transferable. | `Window`, `DedicatedWorker` | [V] WC §8.1 IDL; members of the video chunk confirmed in BCD `EncodedVideoChunk.json` |
| `VideoFrame` | Decoded picture, reference-counted. Serializable and Transferable. Is a `CanvasImageSource`. | same | [V] WC §9.4 |
| `AudioData` | Decoded PCM block, reference-counted. Serializable and Transferable. | same | [V] WC §9.2 |
| `VideoColorSpace` | `primaries`, `transfer`, `matrix`, `fullRange`, each nullable. | same | [V] WC §9.9 |

- Not exposed in `SharedWorker`, `ServiceWorker` or `AudioWorklet`. [V] the IDL `Exposed` lists above; #635 (closed February 2023: "it's not exposed there", because a SharedWorker can outlive its document while frames hold physical resources).
- The spec recommends running the whole pipeline in a worker for real-time media. [V] WC §14.

### 1.2 Codec state machine (identical for the four codecs)

States: `"unconfigured"` (initial), `"configured"`, `"closed"` (final). [V] WC §7.15, §4.2.

| Call | Allowed in | Synchronous effect | Asynchronous effect | Source |
|---|---|---|---|---|
| `new VideoDecoder({output, error})` | n/a | state = unconfigured; `[[key chunk required]]` = true; queue size 0 | none | [V] WC §4.2 |
| `configure(config)` | unconfigured, configured | Throws `TypeError` if the config is invalid, `InvalidStateError` if closed. Sets state = configured **immediately**, sets key-chunk-required. | Blocks the control message queue while the implementation is selected. If unsupported: the codec is **closed** and `error` is called with `NotSupportedError`. | [V] WC §4.5 configure |
| `decode(chunk)` | configured | Throws `InvalidStateError` if not configured; throws `DataError` if a key chunk is required and `chunk.type != "key"` (and implementers SHOULD inspect the bytes to check). Increments `decodeQueueSize`. | Decoding. An error **closes** the codec with `EncodingError`. | [V] WC §4.5 decode |
| `encode(frame, options)` | configured | Throws `TypeError` if the frame is detached, `DataError` if the frame's rotation/flip differs from the first frame's. **Clones the frame**, so the caller may close its own reference at once. Increments `encodeQueueSize`. | Encoding. Error closes the codec with `EncodingError`. | [V] WC §6.5 encode |
| `flush()` | configured | Returns a promise (rejected with `InvalidStateError` if not configured). Decoder only: sets key-chunk-required = true. | Emits all pending outputs, then resolves, in the same task. | [V] WC §4.5 flush, §6.5 flush |
| `reset()` | unconfigured, configured | State = unconfigured. Drops all queued control messages, zeroes the queue size (firing `dequeue`), rejects pending flush promises with `AbortError`. Throws `InvalidStateError` if closed. | "Signal the implementation to cease producing output." | [V] WC §4.6 Reset VideoDecoder |
| `close()` | any but closed | Reset, then state = closed, resources released. `error` callback is **not** called for `AbortError`. | none | [V] WC §4.6 Close VideoDecoder |
| `isConfigSupported(config)` (static) | n/a | Rejects with `TypeError` if invalid. | Resolves `{supported, config}` where `config` is a deep copy holding **only the members the browser recognised**. | [V] WC §4.5, §7.2 |

Things an API designer should not miss:

1. **`configure()` never fails synchronously for "unsupported".** It reports through the error callback, later, and the codec is then closed for good. [V] WC §4.5 configure steps.
2. **Any decode or encode error is fatal.** The codec closes; a new object must be made. There is no "skip this frame and continue". [V] WC §4.5 decode ("run the Close VideoDecoder algorithm with EncodingError").
3. **Reconfiguring a configured decoder is allowed** without `reset()`; the next chunk must be a key chunk. [V] WC §4.5 configure (only the closed state throws).
4. **Outputs queued before `reset()` are not clearly cancelled.** An open pull request, #969 "Abort pending output callbacks and flushes on reset()" (opened 2026-10-08), exists to fix this. [V] GitHub search result for `repo:w3c/webcodecs flush`; the PR text itself was not read.

### 1.3 The control message queue and the work queue

- Every method call enqueues a *control message*. Messages run in order on the owning thread. A message returns "processed" or "not processed"; a blocking message sets `[[message queue blocked]]`. [V] WC §2.2.
- Real work runs on a per-codec parallel queue, the `[[codec work queue]]`. Results come back as **tasks on the event loop of the global that owns the codec**, through a per-codec task source. [V] WC §2.3.
- Consequence [I]: the output and error callbacks only run when the owning thread returns to its event loop. A Wasm guest that runs without yielding in the worker that owns the decoder will never see an output.

### 1.4 Backpressure: `decodeQueueSize`, saturation, `dequeue`

- *Codec saturation*: the underlying codec has reached "an implementation specific maximum" of active requests. That maximum "may be any value greater than 1, including infinity". [V] WC §1 "Codec Saturation".
- While saturated, further `decode()`/`encode()` calls stay in the control queue and count in `decodeQueueSize`/`encodeQueueSize`. The count drops when the message is handed to the codec, **not** when its output appears. [V] WC §4.5 "Running a control message to decode".
- The `dequeue` event fires when the size decreased; it is coalesced by a `[[dequeue event scheduled]]` flag "to avoid event spam". [V] WC §4.1, §4.6. `dequeue` shipped in Chrome 106, later than the rest of the API (94). [V] BCD.
- There is **no hard limit and no rejection**: the queue is unbounded, and the application is expected to watch the size. [I] from the absence of any limit in WC §4.5.
- Chrome's encoder queue size is reported as unreliable: "`encodeQueueSize` unpredictable after `encode()`", Chromium 459838287, closed "won't fix". [V] MB-BUGS.

### 1.5 Key-frame rules

- A key chunk is required after construction, after every `configure()`, and after every decoder `flush()`. [V] WC §4.2, §4.5.
- The encoder has no such rule after `flush()`. [V] WC §6.5 flush (no key-related step).
- What counts as a key chunk is per codec (REG):

| Codec | A `key` chunk must contain | Source |
|---|---|---|
| AVC, `avc` format | an IDR picture | [V] REG AVC §4 |
| AVC, Annex B | an IDR picture **and** all parameter sets needed | [V] REG AVC §4 |
| HEVC | IDR, CRA or BLA picture (plus parameter sets when Annex B) | [V] REG HEVC §4 |
| VP8 / VP9 | `key_frame` true / `frame_type == KEY_FRAME` | [V] REG VP8 §4, VP9 §4 |
| AV1 | `OBU_SEQUENCE_HEADER` before the first frame header, which has `frame_type == KEY_FRAME`, `show_frame == 1`, `show_existing_frame == 0` | [V] REG AV1 §4 |
| AAC, Opus, MP3, FLAC, Vorbis, PCM | every chunk is `key` | [V] REG, each §4 |

- Open issue #650 (2023, 28 comments): H.264 I-frames with a recovery-point SEI are not accepted as key frames. Chromium 424836493 "rejects non-IDR AVC keyframes" is open. [V] GitHub open-issue list; MB-BUGS.

### 1.6 What `flush()` guarantees, and what it costs

- Guarantee: all earlier control messages complete and all *internal pending outputs* are emitted before the promise resolves. "The underlying codec implementation MUST emit all outputs in response to a flush." [V] WC §1 "Internal Pending Output", §4.5 flush.
- Cost: the decoder then needs a key frame. There is no "drain but keep the reference frames" call. [V] WC §4.5 flush; #698.
- #698 (2023-06-30, 34 comments, closed 2024-05-08 without a spec change) asked for a non-destructive flush. The editors declined: some hardware and Android MediaCodec decoders cannot do it, so it cannot be a MUST. `optimizeForLatency` is the only tool, and in Chromium it "only disables decoder threading". [V] #698 as summarised.

### 1.7 Output order

- "VideoDecoder requires that frames are output in the order they expect to be presented, commonly known as presentation order." The browser reorders if the platform decoder does not. [V] WC §4.5 decode, NOTE.
- Input is in decode order. A chunk has one timestamp, the presentation timestamp. There is no decode timestamp field. [V] WC §8.1 IDL, §1 "Presentation Timestamp"; #55 (closed 2021-08-04 by PR #320).
- Reasons recorded in #55: only Apple's VideoToolbox emits decode order; FFmpeg, Media Foundation and Android MediaCodec emit presentation order; a decode-order mode "could be added later through config extension". [V] #55 as summarised.
- Safari shipped a bug here: H.264 and HEVC frames came out in decode order (WebKit 263901, reported 2023-10; a related WebKit 287516 is listed as fixed). [V] #55 later comments; MB-BUGS.
- There is **no signal of the reorder depth** (how many more inputs a frame needs before it can be output). [I] from the absence of any such member in WC §7.6 and §9.4.
- Nauta's native path already hits the VideoToolbox case: "Frames come out in decode order; the guest keeps them in presentation order." [V] PLAN:123-124.

### 1.8 Error classes

| DOMException | When | Delivery | Source |
|---|---|---|---|
| `TypeError` | invalid config; detached frame; `copyTo` buffer too small (video) | sync throw / rejected promise | [V] WC §4.5, §6.5, §9.4.5 |
| `InvalidStateError` | wrong state; closed frame | sync throw / rejected promise | [V] WC §4.5, §9.4.5 |
| `DataError` | key chunk required; encoder orientation changed | sync throw | [V] WC §4.5, §6.5 |
| `NotSupportedError` | unsupported config (async, closes codec); `copyTo` conversion unsupported | error callback / rejected promise | [V] WC §4.5, §9.2.7 |
| `EncodingError` | decode or encode failure (closes codec) | error callback | [V] WC §4.5 |
| `QuotaExceededError` | the browser reclaimed the codec (closes codec) | error callback | [V] WC §11 |
| `AbortError` | pending `flush()` rejected by `reset()`/`close()` | rejected promise only | [V] WC §4.6 |
| `RangeError` | `AudioData.copyTo` destination too small | sync throw | [V] WC §9.2.4 |
| `DataCloneError` | transfer of a closed frame; `forStorage` serialisation | sync throw | [V] WC §9.4.7 |

### 1.9 Resource reclamation

- The browser MAY close a codec with `QuotaExceededError` when resources are short. It may only reclaim a codec that is *inactive* (no progress on its work queue for **10 seconds**) or *background* (owning document hidden). An active foreground codec MUST NOT be reclaimed. [V] WC §11.
- Exceptions for active background codecs: encoders; decoders when an active encoder of the same kind exists in the same global; an `AudioDecoder` whose tab is audibly playing. [V] WC §11.
- Field report: a multi-camera viewer loses its decoders in a background tab (#889, open, 2025-04). A Chromium contributor's answer was to close decoders on visibility change and restart from a key frame. [V] #889 as summarised.

---

## 2. Config fields and their native equivalents

All "native equivalent" cells are **[I]** (from memory of the platform APIs; not re-read for this report). The WebCodecs column is [V] WC §7.5 to §7.14 unless noted.

### 2.1 `VideoDecoderConfig` ([V] WC §7.6)

| Field | Type / default | Meaning | Native equivalent [I] |
|---|---|---|---|
| `codec` | string, required | Codec string, see 2.5 | VideoToolbox: `CMVideoCodecType` + profile from the parameter sets. Media Foundation: `MF_MT_SUBTYPE` (`MFVideoFormat_H264`, `_HEVC`, `_VP90`, `_AV1`). VA-API: `VAProfile*`. |
| `description` | bytes, optional | Codec "extradata", see 2.6 | VT: `CMVideoFormatDescriptionCreateFromH264ParameterSets` / `...HEVCParameterSets`, or the `avcC`/`hvcC` atom under `kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms`. MF: `MF_MT_MPEG_SEQUENCE_HEADER` or in-band Annex B. VA-API: none; the host parses SPS/PPS itself. |
| `codedWidth`, `codedHeight` | u32, optional, both or neither | Coded size incl. padding. "Used when selecting a codec implementation". | `CMVideoDimensions`; `MF_MT_FRAME_SIZE`; `vaCreateContext` size. |
| `displayAspectWidth`, `displayAspectHeight` | u32, optional | Display aspect ratio, copied to output frames | `kCVImageBufferPixelAspectRatioKey`; `MF_MT_PIXEL_ASPECT_RATIO`. |
| `colorSpace` | `VideoColorSpaceInit` | Overrides in-band colour info. Null members are underspecified (spec has a FIXME; issue #940, 2026-06, "ColorSpace override is not well defined"). [V] WC §4.6; open-issue list | `kCVImageBufferColorPrimariesKey` / `TransferFunctionKey` / `YCbCrMatrixKey`; `MF_MT_VIDEO_PRIMARIES` / `MF_MT_TRANSFER_FUNCTION` / `MF_MT_YUV_MATRIX` / `MF_MT_VIDEO_NOMINAL_RANGE`. |
| `hardwareAcceleration` | `"no-preference"` (default), `"prefer-hardware"`, `"prefer-software"` | A hint; the browser "may ignore these values in some or all circumstances". [V] WC §7.9 | VT: `kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder` / `Require...`. MF: `MFT_ENUM_FLAG_HARDWARE` vs `MFT_ENUM_FLAG_SYNCMFT`. Linux: VA-API vs a software decoder. |
| `optimizeForLatency` | bool, false | Hint: minimise the chunks needed before a frame is output | MF: `CODECAPI_AVLowLatencyMode`. VT: no direct switch; the host controls reordering itself. FFmpeg: `AV_CODEC_FLAG_LOW_DELAY`, no frame threads. |
| `rotation` | double, 0 | Sets `rotation` on output frames (degrees clockwise) | Container metadata (`tkhd` matrix); applied by the renderer. |
| `flip` | bool, false | Sets `flip` on output frames (horizontal, after rotation) | same |

`rotation`/`flip` are new: Chrome 138 only; Firefox and Safari do not have them. [V] BCD `VideoDecoder.configure.rotation_option`.

### 2.2 `VideoEncoderConfig` ([V] WC §7.8) and per-frame options ([V] WC §7.13)

| Field | Type / default | Meaning | Native equivalent [I] |
|---|---|---|---|
| `codec` | string | Profile/level are an upper bound for the encoder. [V] WC §7.1 | VT: `kVTCompressionPropertyKey_ProfileLevel`. MF: `MF_MT_MPEG2_PROFILE`, `MF_MT_MPEG2_LEVEL`. |
| `width`, `height` | u32, required | Encoded size. The encoder MUST scale a frame whose visible size differs. | VT session dimensions (it scales). MF needs a video processor MFT. |
| `displayWidth`, `displayHeight` | u32 | Intended display size, mostly pass-through | pixel aspect ratio properties |
| `bitrate` | u64, bits/s | Average bitrate | `kVTCompressionPropertyKey_AverageBitRate`; `MF_MT_AVG_BITRATE` / `CODECAPI_AVEncCommonMeanBitRate`. |
| `framerate` | double | Rate-control input; a deadline in realtime mode | `kVTCompressionPropertyKey_ExpectedFrameRate`; `MF_MT_FRAME_RATE`. |
| `hardwareAcceleration` | as above | hint | `kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder`; hardware MFT enumeration. |
| `alpha` | `"discard"` (default), `"keep"` | Keep alpha; output arrives as `metadata.alphaSideData` | VT: HEVC with alpha. Elsewhere mostly unsupported. |
| `scalabilityMode` | string, e.g. `"L1T2"`, `"L1T3"` (WebRTC-SVC names) | Temporal/spatial layers; output carries `svc.temporalLayerId` | VT: `kVTCompressionPropertyKey_BaseLayerFrameRateFraction`. MF: `CODECAPI_AVEncVideoTemporalLayerCount`. |
| `bitrateMode` | `"variable"` (default), `"constant"`, `"quantizer"` | Rate control. `quantizer` = per-frame QP in the encode options. [V] WC §7.14 | VT: `AverageBitRate` / `ConstantBitRate` / QP limits. MF: `CODECAPI_AVEncCommonRateControlMode`. |
| `latencyMode` | `"quality"` (default), `"realtime"` | Realtime MAY drop frames and lose quality; quality MUST NOT drop frames. [V] WC §7.11 | `kVTCompressionPropertyKey_RealTime`; `CODECAPI_AVLowLatencyMode`. |
| `contentHint` | string | Hint; MUST NOT cause the config to be refused | none direct |
| `avc: {format}` | `"avc"` (default) or `"annexb"` | Output packaging. In `avc` format SPS/PPS are delivered as `metadata.decoderConfig.description`. [V] REG AVC §5 | VT emits AVCC natively; MF emits Annex B natively. One side always converts. |
| `hevc: {format}` | `"hevc"` (default) or `"annexb"` | same | [V] REG HEVC §5 |

Per-frame `VideoEncoderEncodeOptions`:

| Field | Meaning | Source | Native equivalent [I] |
|---|---|---|---|
| `keyFrame` (bool, false) | true = MUST be a key frame | [V] WC §7.13 | `kVTEncodeFrameOptionKey_ForceKeyFrame`; `CODECAPI_AVEncVideoForceKeyFrame`. |
| `avc.quantizer`, `hevc.quantizer` | per-frame QP, 0 to 51 | [V] REG AVC §6, HEVC §6 | `CODECAPI_AVEncVideoEncodeQP`; VT QP properties. |
| `vp9.quantizer`, `av1.quantizer` | per-frame q index, 0 to 255 | [V] REG VP9 §5, AV1 §5 | libvpx / libaom / hardware-specific. |

Encoder output: `output(chunk, metadata)` with `metadata = {decoderConfig?, svc?, alphaSideData?}`. `decoderConfig` is present only when it changed (so: on the first chunk and after a reconfigure). The browser MUST make it complete enough to decode the output. [V] WC §6.6, §6.7.

### 2.3 `AudioDecoderConfig` ([V] WC §7.5) and `AudioEncoderConfig` ([V] WC §7.7)

| Field | Decoder | Encoder | Native equivalent [I] |
|---|---|---|---|
| `codec` | required | required | AudioToolbox `mFormatID` (`kAudioFormatMPEG4AAC`, `kAudioFormatOpus`, `kAudioFormatFLAC`); MF `MFAudioFormat_AAC`, `_Opus`, `_FLAC`. |
| `sampleRate` | required, non-zero; **ignored** for AAC and MP3, **overridden** by the description for FLAC and Vorbis. [V] REG AAC §3, MP3 §3, FLAC §3, Vorbis §3 | required | `mSampleRate`; `MF_MT_AUDIO_SAMPLES_PER_SECOND`. |
| `numberOfChannels` | required, non-zero; same caveats | required | `mChannelsPerFrame`; `MF_MT_AUDIO_NUM_CHANNELS`. |
| `description` | optional bytes, see 2.6 | n/a (returned in `metadata.decoderConfig`) | AudioConverter magic cookie; `MF_MT_USER_DATA`. |
| `bitrate` | n/a | u64 bits/s | `kAudioConverterEncodeBitRate`; `MF_MT_AUDIO_AVG_BYTES_PER_SECOND`. |
| `bitrateMode` | n/a | `"variable"` (default) or `"constant"` | `kAudioCodecPropertyBitRateControlMode`. |
| `opus: {format, signal, application, frameDuration, complexity, packetlossperc, useinbandfec, usedtx}` | n/a | `frameDuration` default 20000 µs; `complexity` 0 to 10; `format` `"opus"` or `"ogg"`. [V] REG Opus §6 | libopus `OPUS_SET_*` controls. |
| `aac: {format}` | n/a | `"aac"` (default) or `"adts"`. [V] REG AAC §6 | `MF_MT_AAC_PAYLOAD_TYPE` (0 raw, 1 ADTS). |
| `flac: {blockSize, compressLevel}` | n/a | `compressLevel` 0 to 8, default 5. [V] REG FLAC §5 | libFLAC. |

Priming samples (new in the 2026 drafts): `AudioDecoder` has a `[[priming samples to discard]]` slot. The decoder removes that many leading frames and **moves the output timestamp forward** by the removed duration. [V] WC §3.6 "Output AudioData". Per codec: Opus takes it from the `Pre-skip` field of the description; MP3 from an Info/Xing header in the first chunk; AAC is 0 unless the first chunk carries in-band delay info. [V] REG Opus §5, MP3 §5, AAC §5. Related open issue: #626 (priming and padding without a container).

### 2.4 `AudioEncoder` / `VideoEncoder` shape

Same methods as the decoders with `encode()` in place of `decode()` and `encodeQueueSize`. `AudioEncoder.encode(AudioData)` takes no options. [V] WC §5 IDL, §6 IDL.

### 2.5 Codec strings

A valid codec string describes one codec and "is unambiguous about codec profile, level, and constraint bits". Only the value of a MIME `codecs=` parameter is accepted, not a MIME type. [V] WC §7.4.

| Registry entry | Form | Defined by | Source |
|---|---|---|---|
| `avc1.*`, `avc3.*` | `avc1.PPCCLL`: 6 hex digits = profile_idc, constraint flags, level_idc | RFC 6381 §3.4; ISO 14496-15 §5.4.1 | [V] REG AVC §1; the field breakdown is [I] |
| `hev1.*`, `hvc1.*` | four dot-separated fields, e.g. `hvc1.1.6.L120.B0` | ISO 14496-15 §E.3 | [V] REG HEVC §1; example from MDN-CS |
| `vp8` | fixed | | [V] REG VP8 §1 |
| `vp09.*` | `vp09.PP.LL.DD[...]`, e.g. `vp09.00.40.08.00` | VP9-ISOBMFF "Codecs Parameter String" | [V] REG VP9 §1; example from MDN-CS |
| `av01.*` | `av01.P.LLT.DD[...]`, e.g. `av01.0.08M.08` | AV1-ISOBMFF §5 | [V] REG AV1 §1; example from MDN-CS |
| `mp4a.*` | `mp4a.40.2` AAC-LC; `mp4a.40.5` HE-AAC; `mp4a.40.29` HE-AACv2; `mp4a.40.42` xHE-AAC; `mp4a.67` MPEG-2 AAC-LC; also `mp4a.40.02`, `mp4a.40.05` | | [V] REG AAC §1 |
| `opus`, `flac`, `vorbis` | fixed | | [V] REG |
| `mp3` | also `mp4a.69`, `mp4a.6B` | | [V] REG MP3 §1 |
| `ulaw`, `alaw` | fixed | | [V] REG table |
| `pcm-*` | `pcm-u8`, `pcm-s16`, `pcm-s24`, `pcm-s32`, `pcm-f32` (interleaved) | | [V] REG PCM §1 |

Support check rules: a decoder must support the **exact** profile, level and constraint bits; an encoder must support the exact profile and may use a lower level. [V] WC §7.1.

### 2.6 `description` versus in-band formats

| Codec | With `description` | Without `description` | Source |
|---|---|---|---|
| AVC | `AVCDecoderConfigurationRecord` (`avcC`); chunks are length-prefixed NAL units ("avc format") | chunks are Annex B with parameter sets in-band | [V] REG AVC §2, §3 |
| HEVC | `HEVCDecoderConfigurationRecord` (`hvcC`); "hevc format" | Annex B | [V] REG HEVC §2, §3 |
| VP8, VP9, AV1 | not used | one frame (VP8/VP9) or one temporal unit of OBUs in low-overhead format (AV1) | [V] REG VP8/VP9/AV1 §2, §3 |
| AAC | `AudioSpecificConfig`; chunks are raw `raw_data_block()` | chunks are ADTS frames. xHE-AAC must use the raw format. | [V] REG AAC §2, §3 |
| Opus | optional Ogg Opus Identification Header (`OpusHead`); selects "ogg format" | raw Opus packets | [V] REG Opus §2, §3 |
| FLAC | **required**: `fLaC` + STREAMINFO block | invalid | [V] REG FLAC §3 |
| Vorbis | **required**: Xiph extradata (the three header packets) | invalid | [V] REG Vorbis §3 |
| MP3, PCM | not used | one MP3 frame; raw interleaved samples | [V] REG MP3 §3, PCM §3 |

- A chunk is always exactly one access unit / frame / packet. There is no partial-chunk or streaming input. [V] REG AVC §2 ("an access unit"), others §2.
- Open issue #826 (2024): should a description be required for Opus with more than 2 channels. [V] open-issue list.

---

## 3. `VideoFrame`

### 3.1 Geometry and metadata

| Attribute | Meaning | Source |
|---|---|---|
| `codedWidth`, `codedHeight` | Size including non-visible padding | [V] WC §9.4.3 |
| `codedRect` | `{0, 0, codedWidth, codedHeight}`; null when closed | [V] WC §9.4.3 |
| `visibleRect` | The rectangle to show (crop); null when closed | [V] WC §9.4.3 |
| `displayWidth`, `displayHeight` | Size "when displayed after applying rotation and aspect ratio adjustments" | [V] WC §9.4.3 |
| `rotation` | Degrees clockwise, applied before flip. Type `double`. | [V] WC §9.4.1 |
| `flip` | Horizontal flip, applied after rotation | [V] WC §9.4.1 |
| `timestamp` | `long long`, microseconds | [V] WC §9.4 IDL |
| `duration` | `unsigned long long?`, microseconds | [V] WC §9.4 IDL |
| `colorSpace` | `VideoColorSpace`, members may be null | [V] WC §9.4 IDL, §9.9 |
| `format` | `VideoPixelFormat?`. **Null** "whenever the underlying format does not map to a VideoPixelFormat" | [V] WC §9.4.3 |
| `metadata()` | Registry-defined dictionary: `segments`, `captureTime`, `receiveTime`, `rtpTimestamp`, `backgroundBlur`, `backgroundSegmentationMask` | [V] WC §9.4.5; VFM §2 |

- Rendering order of operations: colour conversion, crop to `visibleRect`, rotate, flip. [V] WC §9.4.8.
- The spec itself has an open issue that coded size, visible rectangle and display size need definitions and diagrams (#166). [V] WC Issues Index.
- Decoder output timestamps and durations are copied from the chunk that produced the frame. [V] WC §4.6 "Output VideoFrames".
- Shipping: `rotation`/`flip` Chrome 138 only; `metadata()` Chrome 145 only. [V] BCD `VideoFrame.json`.

### 3.2 Pixel formats

The enum, in full: [V] WC §9.8.

| Family | 8-bit | 10-bit | 12-bit |
|---|---|---|---|
| 4:2:0 planar Y,U,V | `I420` | `I420P10` | `I420P12` |
| 4:2:0 + alpha | `I420A` | `I420AP10` | `I420AP12` |
| 4:2:2 planar | `I422` | `I422P10` | `I422P12` |
| 4:2:2 + alpha | `I422A` | `I422AP10` | `I422AP12` |
| 4:4:4 planar | `I444` | `I444P10` | `I444P12` |
| 4:4:4 + alpha | `I444A` | `I444AP10` | `I444AP12` |
| 4:2:0 biplanar Y,UV | `NV12` | none | none |
| packed RGB | `RGBA`, `RGBX`, `BGRA`, `BGRX` | none | none |

- High-bit-depth samples are 16-bit little-endian. [V] MDN `VideoFrame/format` page, as summarised.
- There is no 10-bit biplanar format (P010) and no NV21. [V] WC §9.8 enum. Consequence [I]: a 10-bit hardware frame (P010 on Windows, `x420` on Apple) either reports `format == null` or is converted.
- I420: chroma planes are `ceil(codedWidth/2)` by `ceil(codedHeight/2)`; the visible rectangle offset must be even. [V] WC §9.8 "I420".
- When the high-bit-depth formats shipped per browser: **not verified**. Chrome's tests pass for `I420P10`, `I422P10`, `I444P12`; Firefox failed them as of Mozilla bug 1973870; Chromium 524008896 "I444AP12 not recognized" is open. [V] search summary of the WPT results and MB-BUGS; no intent-to-ship thread was found.
- What a hardware decoder really returns [I]: usually NV12 (8-bit), often as an opaque GPU texture; Chrome may report `format: null` for such frames on some platforms.

### 3.3 `copyTo()` and `allocationSize()`

- `allocationSize(options)` is synchronous; `copyTo(destination, options)` returns `Promise<sequence<PlaneLayout>>`. [V] WC §9.4 IDL.
- `destination` is an `AllowSharedBufferSource`: a view on a `SharedArrayBuffer` (and so on shared Wasm memory) is accepted. [V] WC §9.4 IDL.
- Options: [V] WC §9.5, §9.7.

| Option | Meaning |
|---|---|
| `rect` | Source rectangle; default `visibleRect`. Must be sample-aligned for the format, and the default "does not necessarily meet" that, so the call can reject. |
| `layout` | Per plane `{offset, stride}` in the destination; default tightly packed. Planes must not overlap. |
| `format` | Only `RGBA`, `RGBX`, `BGRA`, `BGRX` may be requested. No YUV-to-YUV conversion (e.g. NV12 to I420). |
| `colorSpace` | `PredefinedColorSpace` target for RGB output; default `srgb`. Ignored otherwise. |

- The result lists the `{offset, stride}` the browser used. [V] WC §9.7.
- Promises from several `copyTo` calls "are not guaranteed to resolve in the order they were returned". [V] WC §9.4.5.
- `copyTo` rejects with `NotSupportedError` if `format` is null and no RGB format was requested. [V] WC §9.4.5.
- The `format` option shipped in Chrome 127 and Firefox 130; **Safari does not have it**. [V] BCD `VideoFrame.copyTo.format_property`.
- Open issue #955 (2026-10): "VideoFrame.copyTo is manipulating JS objects in a background queue". [V] open-issue list.
- `copyTo` is the slow path. Nauta measured about 10% dropped frames at 480p60 with `copyTo` RGBA, then NAPI, then Skia, then a GPU upload. [V] PLAN:16-18.

### 3.4 Lifetime: `clone()`, `close()`

- A `VideoFrame` holds a reference to a *media resource*. `clone()` adds a reference; `close()` drops it. The resource lives while any reference lives. [V] WC §9.1.2.
- "The underlying media resources are owned by the VideoDecoder and failing to release them (or waiting for garbage collection) can cause decoding to stall." [V] WC §4.5 decode, NOTE.
- Why [V] WC §1 "Codec System Resources", §13.3: frames may be GPU memory or entries of a fixed decoder buffer pool; "retaining VideoFrame instances until decoding stalls can reveal hardware or driver buffer pool sizes".
- The pool size is not exposed, and a stall raises no error or event. [I] from the absence of either in WC.
- After `close()`: `format`, `codedRect`, `visibleRect` are null; methods throw `InvalidStateError`. [V] WC §9.4.3, §9.4.5.

### 3.5 Transfer between workers

- `VideoFrame` and `AudioData` are both Serializable and Transferable. [V] WC §9.2 IDL, §9.4 IDL.
- Transfer moves the resource reference and **closes the source**. Serialisation (plain `postMessage`) acts like `clone()`: two objects, one resource, no pixel copy. [V] WC §9.1.3, §9.4.7.
- Storage serialisation (`forStorage`) throws `DataCloneError`. [V] WC §9.4.7.
- Frames cannot be sent to a service worker (a WPT test checks this). [V] #635 as summarised.
- `EncodedVideoChunk`/`EncodedAudioChunk` are serializable but not transferable. [V] WC §8.1 IDL.

### 3.6 Construction

- `new VideoFrame(image, init)` from any `CanvasImageSource` (image, video, canvas, `ImageBitmap`, `OffscreenCanvas`, another `VideoFrame`). `init`: `timestamp`, `duration`, `alpha`, `visibleRect`, `rotation`, `flip`, `displayWidth/Height`, `metadata`. [V] WC §9.4 IDL.
- `new VideoFrame(data, init)` from a buffer. `init`: `format`, `codedWidth`, `codedHeight`, `timestamp` (all required), `duration`, `layout`, `visibleRect`, `rotation`, `flip`, `displayWidth/Height`, `colorSpace`, `transfer`, `metadata`. [V] WC §9.4 IDL.
- `transfer: [arrayBuffer]` lets the browser take the buffer without a copy. [V] WC §9.4 IDL; chunk constructor steps in §8.1.2 show the same pattern.

---

## 4. `AudioData`

| Item | Detail | Source |
|---|---|---|
| Attributes | `format` (nullable), `sampleRate` (**float**), `numberOfFrames`, `numberOfChannels`, `duration` (µs, computed as frames / rate), `timestamp` (i64 µs) | [V] WC §9.2 IDL, §9.2.3 |
| Sample formats | `u8`, `s16`, `s32`, `f32` (interleaved) and `u8-planar`, `s16-planar`, `s32-planar`, `f32-planar` | [V] WC §9.3 |
| Ranges | u8: 0..255, bias 128. s16, s32: full signed range. f32: -1.0..+1.0 | [V] WC §9.3.2 |
| 24-bit audio | Stored in `s32` shifted left 8 bits, or in `f32` | [V] WC §9.3.2 |
| Planes | Interleaved = 1 plane of frames × channels. Planar = one plane per channel. | [V] WC §9.3.1 |
| Channel order | Unchanged from the bitstream; "no channel reordering is performed". The container defines the mapping. | [V] WC §9.3.3 |
| `copyTo(dest, {planeIndex, frameOffset, frameCount, format})` | **Synchronous**. `planeIndex` required. Converts format while copying. Conversion to `f32-planar` MUST be supported; others may throw `NotSupportedError`. | [V] WC §9.2 IDL, §9.2.4, §9.2.7 |
| `allocationSize(options)` | Synchronous byte count | [V] WC §9.2.4 |
| `clone()`, `close()`, transfer | Same reference model as `VideoFrame` | [V] WC §9.2.4, §9.2.6 |
| Construct | `new AudioData({format, sampleRate, numberOfFrames, numberOfChannels, timestamp, data, transfer})` | [V] WC §9.2 IDL |

- The intended sink is Web Audio: "request `f32-planar` and use the resulting copy to create an AudioBuffer or render via AudioWorklet." [V] WC §9.2.7 NOTE.
- WebCodecs has no audio output of its own, and is not exposed inside an `AudioWorklet`. [V] WC IDL `Exposed`. So decoded PCM must be copied to a worklet, normally through a `SharedArrayBuffer` ring buffer. [I]
- HE-AAC: the decoder outputs at twice the configured sample rate. [V] MDN-CS.

---

## 5. Decoded frames on the GPU from a worker

### 5.1 `GPUDevice.importExternalTexture({source: VideoFrame})`

- `GPUExternalTextureDescriptor = { required (HTMLVideoElement or VideoFrame) source; PredefinedColorSpace colorSpace = "srgb"; }`. [V] GPU §6.4.1.
- `GPUExternalTexture` is exposed in `Window` and `Worker`. [V] GPU §6.4 IDL.
- It is "a sampleable 2D texture wrapping an external video frame", an immutable snapshot. [V] GPU §6.4.
- Copy or not: it "can be implemented without creating a copy of the imported source, but this depends [on] implementation-defined factors". [V] GPU §6.4 NOTE. Chrome describes it as "potentially in a 0-copy way" from the source YUV data; the intent to ship says the design allows "zero-copy sampling of YUV frame data". [V] CR116; I2S-GPU. Neither promises zero copies on every platform.
- **Lifetime**: a texture from a `VideoFrame` "expires (is destroyed) when, and only when, the source VideoFrame is closed". [V] GPU §6.4.1. (From an `HTMLVideoElement` it expires automatically after the current task.)
- If the frame is dropped without `close()`, the external texture keeps it alive until both are collected, which "may still stall the video decoder". [V] GPU §6.4.1 NOTE.
- Shader side: a `texture_external` binding, read with `textureLoad` or `textureSampleBaseClampToEdge`. One binding uses up to 3 plane textures, a 3D LUT texture and sampler, and a uniform buffer. [V] GPU §6.4, §6.5.
- Colour: contents are converted to `colorSpace` (default `srgb`) with unpremultiplied alpha; values may fall outside [0, 1]. Crop and rotation are part of the hidden metadata. [V] GPU §6.4, §6.4.1.
- `colorSpace: "display-p3"` is Chrome-only. [V] BCD `GPUDevice.importExternalTexture.color_space_display-p3`.

### 5.2 `GPUQueue.copyExternalImageToTexture`

- Source type: `ImageBitmap | ImageData | HTMLImageElement | HTMLVideoElement | VideoFrame | HTMLCanvasElement | OffscreenCanvas`. [V] GPU §11.2.5 typedef `GPUCopyExternalImageSource`.
- Source options: `origin`, `flipY`. Destination options: `colorSpace` (default `srgb`), `premultipliedAlpha` (default false). [V] GPU `GPUCopyExternalImageSourceInfo`, `GPUCopyExternalImageDestInfo`.
- The copy is "captured at the moment that copyExternalImageToTexture() is issued", so the frame can be closed right after the call. [V] GPU §11.2.5.
- For a `VideoFrame` the source size is `displayWidth` × `displayHeight`, not the coded size. [V] GPU "external source dimensions" table.
- This is one GPU-side copy with colour conversion into an ordinary RGBA texture, with no CPU readback. [I]
- The sibling project's JS host already has this as an embedder hook: `copyExternalImage(handle, source, options)` calls `gpu.queue.copyExternalImageToTexture`, and its size helper reads `displayWidth`/`displayHeight` first. [V] WGPU-REF `js/webgpu_host.js:171-175, 3169-3207`.
- The sibling project does **not** support external texture bindings: "webgpu.h has the external texture type but no way to create one." [V] WGPU-REF `js/webgpu_host.js:1300-1302`.

### 5.3 Workers, transfer and `OffscreenCanvas`

- A `VideoFrame` decoded in one dedicated worker can be transferred to the worker that owns the `GPUDevice`; transfer moves the reference without copying pixels. [V] WC §9.1.3.
- Chrome's reviewers were told the same when the feature shipped: "VideoFrames can be used in any worker". [V] I2S-GPU.
- Nauta's plan is exactly this: "Transfer it to the shared GPU worker and use `copyExternalImageToTexture`." [V] PLAN:151-155.
- A `VideoFrame` is a `CanvasImageSource`, so it can also be drawn with 2D `drawImage()` on an `OffscreenCanvas`, or uploaded with WebGL `texImage2D`. [V] WC §9.4 NOTE; the WebGL part is from Chrome's WebCodecs article as summarised.
- Whether a transferred frame stays zero-copy when sampled by a device in another worker (same GPU process) was not verified. [I] expected yes in Chrome, since frames are GPU-process resources.

### 5.4 Support for the GPU path

| Feature | Chrome / Edge | Chrome Android | Firefox | Safari | Source |
|---|---|---|---|---|---|
| `importExternalTexture` with `VideoFrame` | 116 (ChromeOS, macOS, Windows); Linux from 144 on Intel Gen12+ only | 121 | 144, Windows only (partial) | 26 | [V] BCD `GPUDevice.json` |
| `copyExternalImageToTexture` with `VideoFrame` | 116; Linux as above | 121 | **no** | 26 | [V] BCD `GPUQueue.json` |
| WebGPU in Firefox | n/a | n/a | 141 Windows; 145 macOS Tahoe on Apple silicon; not in service workers; no Android | n/a | [V] BCD notes |

---

## 6. Support matrix, late 2026

### 6.1 Interfaces

| Interface | Chrome / Edge | Chrome Android | Firefox desktop | Firefox Android | Safari (macOS, iOS) | Source |
|---|---|---|---|---|---|---|
| `VideoDecoder`, `VideoEncoder`, `EncodedVideoChunk` | 94 | yes | 130 (2024-09-03) | **no** | 16.4 (2023-03-27) | [V] BCD; FX130; WK164 |
| `VideoFrame` | 94 | yes | 130 | 130 per BCD (mirrors desktop) | 16.4 | [V] BCD |
| `AudioDecoder`, `AudioEncoder`, `AudioData` | 94 | yes | 130 | **no** | **26** (2025-09-15) | [V] BCD; WK260 |
| `dequeue` event | 106 | yes | 130 | no | 16.4 / 26 | [V] BCD |
| `ImageDecoder` | 94 | yes | 133 | 133 per BCD | **Technology Preview only** | [V] BCD `ImageDecoder.json` |
| `rotation` / `flip` | 138 | yes | no | no | no | [V] BCD |
| `copyTo({format})` | 127 | yes | 130 | 130 | no | [V] BCD |

- Safari 16.4 shipped "the video portion of" WebCodecs; Safari 26.0 "expands support" with `AudioEncoder` and `AudioDecoder`. [V] WK164; WK260. So Safari 16.4 to 18.x has video codecs but no audio codecs.
- Firefox 130: "Enabled the Web Codecs API on desktop platforms". [V] FX130. Firefox for Android is still listed as unsupported at version 160. [V] CIU. BCD disagrees with itself on Android (`VideoFrame` mirrors desktop, the decoders are false); the enablement bug said "Disabled on Android for now". [V] BCD; search summary of Mozilla bug 1908572.
- Global availability: 92.27% full + 3.65% partial (October 2026 usage data). [V] CIU.
- Chrome 94 release date (September 2021): [I].
- Node.js and Deno: no data in BCD for these interfaces. [V] BCD (no `nodejs`/`deno` keys printed).

### 6.2 Codecs

There is no authoritative per-browser, per-platform codec table. The spec requires none: "Implementers are free to support any combination of codecs or none at all." [V] WC Abstract. What could be established:

| Codec | Chrome / Edge | Safari | Firefox | Source |
|---|---|---|---|---|
| H.264 decode | all platforms; `avc1.42001f` (Baseline 720p) supported for 99.6% of users, `avc1.64003e` (High, 8K level) for 85.9% | yes | yes | [V] MDN-CS (aggregate numbers) |
| VP9 decode | 99.96% or more at every level up to 8K | yes (listed on Apple's test page in 2024) | yes | [V] MDN-CS; search summary |
| AV1 decode | about 87.8% of users at 720p to 4K | only on devices with an AV1 hardware decoder, since Safari 17.0 (example given: iPhone 15 Pro) | yes [I] | [V] MDN-CS; WK170 |
| HEVC decode | since Chrome 107, hardware/platform decoders only; 10-bit and HEVC with alpha since 108. About 73.6% of users. | yes | 136+ on some platforms (not verified) | [V] search summary of the Chromium HEVC tracking notes; MDN-CS; Firefox part [I] |
| HEVC encode | Chromium 130, platform encoders, on by default on Windows, macOS, Android | yes | gaps | [V] search summary of the blink-dev thread; MDN-CS ("significant gaps ... outside Apple platforms") |
| Opus | encode 96.1%, decode 96.5% | 26+ | yes | [V] MDN-CS |
| AAC-LC | encode 90.1%, decode 96.4%. "Not supported in Firefox on any platform, or in any browser on desktop Linux" (the page does not say clearly whether this covers decode as well as encode). | 26+ | see note | [V] MDN-CS |
| MP3, FLAC | decode 96.5%; encode 0% | 26+ | yes | [V] MDN-CS |
| Vorbis | decode 96.5%; encode 3.8% | 26+ | yes | [V] MDN-CS |
| PCM | decode 94.6%; encode 8.7% | 26+ | yes | [V] MDN-CS |
| Temporal SVC | yes | 17.0, software codecs only | ? | [V] WK170 |

Hardware versus software:
- WebCodecs does not tell the page which implementation it got. [I] No attribute for it exists in WC §4 or §7.9; Media Capabilities' `powerEfficient` is the nearest signal ([V] WC §13.1 mentions it).
- `prefer-hardware`/`prefer-software` may be ignored, and may make an otherwise supported config unsupported. [V] WC §7.9.
- Hardware decoders have "higher startup latency but more consistent throughput", are "less robust to inputs that are mislabeled", and at low resolution can be slower and less power-efficient than software. [V] WC §7.9.

### 6.3 Known limits and bugs

| Area | Finding | Source |
|---|---|---|
| Concurrent hardware decoders | No number in the spec. Chromium has a "conservative cap" in its decoder service and per-device VA-API limits (one device class was lowered to 10). | [V] search summary of Chromium sources; exact constants **not verified** |
| Resolution | No limit in the spec; governed by the level in the codec string and the device. 8K H.264 is unsupported for about 14% of users. | [V] MDN-CS |
| Chrome, 144 Hz+ displays | `VideoDecoder` throttled 5 to 10 times (Chromium 552063578, open) | [V] MB-BUGS |
| Chrome Android | A decoder-made `VideoFrame` can be drawn only once (Chromium 579043455, open) | [V] MB-BUGS |
| Chrome macOS | H.264 VideoToolbox decoder ignores `colorSpace`, outputs bt709 (Chromium 532860177, open) | [V] MB-BUGS |
| Chrome | Software AVC decoder dropped initial B-frames (fixed 156.0.8064.0) | [V] MB-BUGS |
| Chrome | AudioDecoder ignored negative timestamps (fixed 156.0.8070.0); `AudioDecoder.isConfigSupported` false positive (fixed 130) | [V] MB-BUGS |
| Safari | Decoder output order wrong for H.264/HEVC (WebKit 263901 / 287516, fixed) | [V] #55; MB-BUGS |
| Safari | HEVC: `isConfigSupported` true but decoding failed (WebKit 262950, reopened) | [V] search summary |
| Safari | AAC encoder treats the first 1024 samples as silence (WebKit 328491, open) | [V] MB-BUGS |
| Firefox | Encoder emits an invalid `avcC`; shifts chunk timestamps by their duration (Mozilla 2082867, 2082890, open) | [V] MB-BUGS |
| Chromium, HEVC/H.264 | Decoders once held the last pictures until flush; fixed after crbug 1462868 | [V] #698 |

`isConfigSupported()` is best-effort: support "can change dynamically" (GPU unplugged, hardware resources exhausted). [V] WC §7.1 NOTE. Browsers may also deliberately report a reduced baseline to limit fingerprinting, and must then apply the same reduction in `configure()`. [V] WC §7.1 NOTE, §13.1.

---

## 7. What WebCodecs does not do, and its known gaps

### 7.1 Out of scope by design

| Not provided | Evidence |
|---|---|
| Containers / demuxing / muxing | "In this specification, encoded media is not containerized." [V] WC §7.4. #24 "API for containers?" was closed in 2019. [V] issue list. `ImageDecoder` is the one exception, and takes a whole file. [V] WC §10.1 |
| A/V sync, clock, buffering, seeking | No such interface in WC. Timestamps are only carried through. [V] WC §1 "Presentation Timestamp". A seeking example is still an open request (#257). [V] open-issue list |
| Rendering and audio output | Frames are drawn by canvas, WebGL or WebGPU; audio goes to Web Audio. [V] WC §9.4 NOTE, §9.2.7 NOTE |
| Network, adaptive streaming | Not in WC. [I] by absence |
| Codec enumeration | Only probing one config at a time; limited on purpose for fingerprinting. [V] WC §13.1 |
| DRM / EME | See 7.2 |
| Bitstream metadata out of the decoder (SPS, VUI, SEI) | Open request #198. [V] open-issue list |

### 7.2 DRM: encrypted chunks are not supported

- There is no encryption member anywhere in the chunk or config dictionaries. [V] WC §7.5, §7.6, §8.
- #41 "Support for content protection" has been open since 2020-02-12 (35 comments), labelled `extension`. No resolution. [V] #41.
- Ideas raised in #41 (none adopted): tie a `MediaKeys` to a decoder; make output frames opaque or tainted (no readback, painting allowed); Chromium prototyped `DecryptConfig` / `SubsampleEntry` / `EncryptionPattern` dictionaries behind a flag from 120.0.6074.0, ClearKey only, "not yet planned to ship". [V] #41 as summarised (comments of 2021-07 and 2023-10).
- Latest position (2025-03-20, Chromium's media lead): EME with WebCodecs still needs MSE; "The only thing this proposal allows is skipping the container demuxing steps in MSE." [V] #41 as summarised.
- Conclusion for design: protected playback on the web still means `<video>` + MSE + EME. A WebCodecs-shaped API cannot carry it in a browser host.

### 7.3 Design gaps and regrets

| Gap | Detail | Source |
|---|---|---|
| No reorder-depth or latency signal | The application cannot tell how many inputs a frame needs before it is output | [I] absence; discussion in #698 |
| No non-destructive drain | `flush()` forces a key frame. Requested in #698, declined. | [V] #698 |
| No decode timestamps, no B-frame control | Input order is the only decode-order signal. Encoders may reorder internally and output in decode order. | [V] #55 |
| Decode order output impossible | Presentation order only; "could be added later" | [V] #55 |
| Silent stalls | Unclosed frames stall the decoder with no event | [V] WC §4.5 NOTE |
| Reclamation of background decoders | 10-second inactivity rule; real applications are hit (#889, #363 open) | [V] WC §11; issues |
| Colour space override underspecified | Spec FIXME; #940 open (2026-06, 25 comments) | [V] WC §4.6; issue list |
| HDR | #384 "HDR support" open since 2021. The enums include `pq` and `hlg` transfers and `bt2020` primaries, but `copyTo`/WebGPU targets are `srgb`/`display-p3` only. | [V] issue list; WC §9.10 to §9.12, §9.5 |
| Alpha | #200, #377 open (WebM alpha decode) | [V] issue list |
| Encoder frame drops are invisible | #742 open | [V] issue list |
| Reference-frame control, long-term references | #285, #743 open | [V] issue list |
| Audio: priming, padding, packet-loss concealment | #626, #558 open; priming partly addressed in the 2026 drafts | [V] issue list; WC §3.6 |
| Inputs are copied | #104 "Detach codec inputs", #212 "memory locality" open | [V] issue list |
| Main-thread exposure | #211 (121 comments) ended with exposure in `Window`; the spec still advises workers | [V] issue list; WC §14 |
| `reset()` and already-queued outputs | PR #969 open | [V] issue list |
| `ImageDecoder` forces whole-file input | #205 open | [V] issue list |

---

## 8. Verdict: WebCodecs as a C ABI of Wasm imports

Context for this section: both siblings already use the same pattern. Imports are plain functions; asynchronous results are **event records** the guest copies out with `poll(buf, cap)` or blocks for with `wait(...)`; in a browser the wait suspends the guest with JSPI. [V] WGPU-REF `docs/architecture.md:76-92, 119-162`.

### 8.1 Maps 1:1

| WebCodecs | C ABI rendering | Note |
|---|---|---|
| Codec object | `u32` handle | |
| `state` | enum 0/1/2 | [V] WC §7.15 |
| Config dictionaries | versioned C structs; codec string and description as `(ptr, len)`; "absent" needs a presence bit per optional field | optional vs zero matters: zero sizes are invalid ([V] WC §7.6) |
| `VideoColorSpace` | 4 small enums, each with an `UNSPECIFIED` value | values are H.273 code points ([V] WC §9.10 to §9.12); passing the H.273 number is simplest |
| `decode(chunk)` | one call: `(decoder, type, timestamp_us i64, duration_us u64 + has_duration, data_ptr, len)` | No chunk object is needed: chunks are immutable values and the browser copies the bytes anyway ([V] WC §8.1.2). A view on shared Wasm memory is accepted ([V] `AllowSharedBufferSource`). |
| `decodeQueueSize` | synchronous getter, and returned by `decode` | |
| `reset()`, `close()` | synchronous calls | |
| `VideoFrame` attributes | one fixed-size info struct | all plain numbers ([V] WC §9.4 IDL) |
| `allocationSize()` | synchronous call | |
| `AudioData.copyTo()` | synchronous call, direct into guest memory | it is synchronous in WebCodecs too ([V] WC §9.2 IDL) |
| `clone()` / `close()` | `retain` / `release` on a frame handle | same reference model ([V] WC §9.1.2) |
| Timestamps | `int64_t` microseconds; durations `uint64_t` microseconds | [V] WC §8.1 IDL |
| Sync errors (`TypeError`, `InvalidStateError`, `DataError`) | status return code | |
| Per-codec extensions (`avc`, `hevc`, `opus`, `aac`, `flac`) | chained extension structs, `webgpu.h` `nextInChain` style | the registry adds members over time ([V] REG §2) |

### 8.2 Does not map

| WebCodecs feature | Why it does not map | What to do |
|---|---|---|
| `output` / `error` callbacks | They are event-loop tasks of the owning global ([V] WC §2.3). A guest that blocks its worker never receives them. | Event records + `poll`/`wait`. In the JS host either JSPI-suspend inside `wait` (sibling pattern) or own the codecs in a separate "media worker" and pass records through shared memory. |
| Promises (`flush`, `isConfigSupported`, `VideoFrame.copyTo`, `ImageDecoder.decode`) | No promise in C | Future id chosen by the guest shim; completion is an event record. `copyTo` promises resolve out of order ([V] WC §9.4.5), so each needs its own id. |
| GC as the backstop for lifetime | A Wasm guest has no GC link to host objects | Explicit handles; the host closes everything a guest still holds when the guest exits. |
| Transfer / structured clone | No analogue; WASIX threads are separate workers in a browser | Frame handles must be valid from any guest thread. The JS host has to keep the real `VideoFrame` in one place (media or GPU worker) and route calls there. |
| `VideoFrame` as `CanvasImageSource`; `new VideoFrame(canvas)` | DOM types | Only the buffer constructor maps. Add "frame from WebGPU texture" later if encoding rendered output matters. |
| `importExternalTexture` | `webgpu.h` cannot create an external texture; the sibling rejects those bindings ([V] WGPU-REF `js/webgpu_host.js:1300-1302`) | A cross-project call: "copy media frame into `WGPUTexture`" (maps to `copyExternalImageToTexture`), and optionally a later external-texture extension. |
| `ReadableStream` input of `ImageDecoder` | Streams | Whole buffer, or leave `ImageDecoder` out of v1. |
| `isConfigSupported` returning the recognised subset of a dictionary | Dictionary reflection | Return a bitmask of recognised fields. |
| `dequeue` as a DOM event | DOM | An event record kind, coalesced as in the spec. |
| Fatal async errors that close the codec | Maps, but is harsh for native hosts that can skip a bad frame (Nauta's device does: "A frame that fails to decode is dropped", [V] PLAN:118) | Keep "error closes the codec" as the portable contract; allow a host capability "non-fatal decode errors" reported as a different event. |

### 8.3 What a C-ABI rendering must add

1. **An explicit event queue.** Record kinds at least: `FRAME_OUTPUT`, `AUDIO_OUTPUT`, `CHUNK_OUTPUT` (encoder; carries type, timestamps, byte length, and flags for "decoder config changed", temporal layer id, alpha side data), `DEQUEUE`, `FLUSH_DONE`, `CONFIG_SUPPORT`, `COPY_DONE`, `CLOSED(reason)`. Order per codec must be preserved, and all outputs of a flush must precede its `FLUSH_DONE` ([V] WC §4.5 flush delivers both in one task).
2. **A generation number on every record.** `reset()` leaves the fate of in-flight outputs unclear ([V] PR #969 open). Increment a per-codec generation on `configure`/`reset`; the guest drops records of old generations.
3. **Frame handles with a visible budget.** WebCodecs stalls silently when frames are held ([V] WC §4.5 NOTE). Add: the number of frames the guest currently holds per decoder, an advertised or recommended maximum, and a `STALLED_ON_FRAMES` event or status.
4. **Capability discovery that works in both hosts.** A browser can only probe ([V] WC §13.1). So make the portable call a *batch probe* (N configs in, N answers out, one future). Native hosts may also offer enumeration; the browser host answers "unknown" there. Report `hardware: yes / no / unknown` in the answer, since WebCodecs cannot say.
5. **Real backpressure.** Keep `queue_size` and `DEQUEUE`, and add an optional high-water mark at which `decode` returns `WOULD_BLOCK` instead of growing an unbounded queue ([V] WC §1: the queue is unbounded by design).
6. **Output format request.** WebCodecs gives the application no say in the decoder's output format, and it can be null ([V] WC §9.4.3). The ABI needs: an `OPAQUE` format value; a way to ask for "GPU-importable, do not read back"; and CPU copy formats. In a browser only RGB conversions exist in `copyTo`, and not in Safari ([V] WC §9.5; BCD); native-format copy (NV12/I420 as produced) is the portable CPU path.
7. **A correlation cookie.** Outputs are matched to inputs only by timestamp ([V] WC §4.6). Let the guest attach a `u64` user value to each chunk and get it back on the frame; the JS host keeps a timestamp-to-cookie map.
8. **Reorder information.** Either an optional "max reorder frames" hint the guest passes (it has the SPS), or a host-reported "frames pending inside the decoder" count. WebCodecs has neither.
9. **Drain capability flag.** Portable contract: `flush` requires a key frame afterwards ([V] WC §4.5). Capability bit `NONDESTRUCTIVE_DRAIN` for native hosts that can do better (#698 shows the demand).
10. **`CLOSED` reasons.** `UNSUPPORTED`, `DECODE_ERROR`, `RECLAIMED`, `DEVICE_LOST`. Reclamation is normal in browsers ([V] WC §11) and session loss is normal natively (VideoToolbox sessions are invalidated on sleep/wake, [V] PLAN:118-119). The guest must be able to rebuild from the next key frame.
11. **Audio priming rule.** State whether the host trims priming samples and shifts timestamps as the 2026 spec does ([V] WC §3.6), so native hosts match the browser.
12. **A reserved, unsupported slot for decryption config**, so protected content can be added without a new ABI major version, while being honest that a browser host cannot implement it ([V] #41).

### 8.4 Sketch (illustrative only, not a proposal of names)

```c
typedef uint32_t wmedia_codec;   // decoder or encoder handle
typedef uint32_t wmedia_frame;   // VideoFrame or AudioData handle, refcounted

typedef struct {
  uint32_t struct_size, present;      // presence bits for optional fields
  const char *codec; uint32_t codec_len;          // "avc1.64001f"
  const uint8_t *description; uint32_t description_len;   // avcC, hvcC, ASC...
  uint32_t coded_width, coded_height, display_aspect_width, display_aspect_height;
  uint8_t primaries, transfer, matrix, full_range;       // H.273 values, 0xFF = unspecified
  uint8_t hardware;            // 0 no-preference, 1 prefer-hardware, 2 prefer-software
  uint8_t optimize_for_latency, flip; uint16_t rotation_degrees;
  uint32_t output_request;     // OPAQUE_GPU | NATIVE_CPU | ...
  const void *next;            // codec-specific chain
} wmedia_video_decoder_config;

int32_t wmedia_video_decoder_create(wmedia_codec *out);
int32_t wmedia_video_decoder_configure(wmedia_codec, const wmedia_video_decoder_config *);
int32_t wmedia_video_decoder_decode(wmedia_codec, uint32_t flags /* KEY */, int64_t pts_us,
                                    uint64_t duration_us, const uint8_t *data, uint32_t len,
                                    uint64_t cookie, uint32_t *queue_size_out);
int32_t wmedia_codec_flush(wmedia_codec, uint64_t future);   // -> FLUSH_DONE record
int32_t wmedia_codec_reset(wmedia_codec);                    // bumps generation
int32_t wmedia_codec_close(wmedia_codec);

uint32_t wmedia_poll(uint8_t *buf, uint32_t cap);            // event records
uint32_t wmedia_wait(uint64_t timeout_ns, uint32_t epoch, uint8_t *buf, uint32_t cap);

int32_t wmedia_frame_retain(wmedia_frame);
int32_t wmedia_frame_release(wmedia_frame);
uint32_t wmedia_frame_allocation_size(wmedia_frame, const void *copy_options);
int32_t wmedia_frame_copy_to(wmedia_frame, uint8_t *dst, uint32_t cap,
                             const void *copy_options, uint64_t future);   // -> COPY_DONE
// In wasmer-webgpu, or a bridge header:
int32_t wmedia_frame_copy_to_texture(wmedia_frame, uint32_t wgpu_queue, uint32_t wgpu_texture,
                                     const void *dest_options);
```

---

## Implications for the wasmer-media design

1. **Use WebCodecs as the model for the codec half almost unchanged.** Four codecs, three states, configure/decode/flush/reset/close, immutable chunks, reference-counted frames. It maps cleanly to handles and structs (8.1), and it is what the browser host must speak anyway. Traces to 1.1, 1.2, 8.1.
2. **Replace callbacks and promises with the sibling event-record queue** (`poll`/`wait`/epoch, JSPI in the browser). WebCodecs outputs are event-loop tasks, so a blocked guest worker would never see them. Decide early between "JSPI-suspend in `wait`" and "codecs live in a dedicated media worker"; the second also puts every `VideoFrame` in one place for transfer to the GPU worker. Traces to 1.3, 5.3, 8.2.
3. **Do not model `EncodedVideoChunk` as an object.** Pass type, timestamps and bytes straight to `decode`. One copy out of Wasm memory is unavoidable in the browser. Traces to 8.1, 3.6.
4. **Frame handles must be explicit, counted and bounded.** Unreleased frames stall hardware decoders silently, and an imported GPU texture extends a frame's life. Expose the held-frame count and a stall signal; close all of a guest's frames on exit. Traces to 3.4, 5.1, 8.3 item 3.
5. **Make the GPU path the primary output, and make it a cross-project call.** `copyExternalImageToTexture` with a `VideoFrame` works in Chrome 116+, Chrome Android 121+ and Safari 26+ (not Firefox), needs no new shader binding type, and the sibling JS host already implements the copy. `importExternalTexture` saves that one GPU copy but needs `texture_external`, which `webgpu.h` cannot create today. Ship the copy first; treat external textures as a later optimisation. Traces to 5.1, 5.2, 5.4.
6. **Keep a CPU path but do not depend on conversion.** `copyTo` is async, only converts to RGB, and Safari lacks even that. Offer "copy in the frame's own format" (NV12 or I420 as produced) with plane layouts, and let the guest or its renderer convert. `format` can be null, so `OPAQUE` must be a legal answer. Traces to 3.2, 3.3, 8.3 item 6.
7. **Capability discovery = batch probe, not enumeration.** Browsers only answer `isConfigSupported(config)`, results can change at run time, and can be deliberately coarse. Natively the same probe is easy. Include a hardware/software/unknown field. Traces to 1.2, 6.2, 6.3, 8.3 item 4.
8. **Keep codec strings and `description` bytes exactly as WebCodecs defines them** (`avc1.PPCCLL`, `avcC`, `hvcC`, `AudioSpecificConfig`, `OpusHead`, FLAC and Vorbis headers; Annex B / ADTS when the description is absent). The browser host passes them through; native hosts need one shared parser to map them to `CMVideoFormatDescription`, `IMFMediaType` or VA-API parameter buffers. Traces to 2.5, 2.6.
9. **Presentation-order output is the contract; the host reorders.** VideoToolbox emits decode order, and Safari got this wrong once. Put the reorder buffer in the host, not in every guest. Add what WebCodecs lacks: a pending-frame count or reorder hint, and a per-chunk cookie. Traces to 1.7, 8.3 items 7 and 8.
10. **Define `flush` as destructive (key frame next) for portability, with an optional non-destructive drain capability.** The browser cannot do better; VideoToolbox and FFmpeg can. Traces to 1.6, 7.3.
11. **Treat "codec closed by the host" as a normal event**, with a reason. Browsers reclaim inactive or background codecs after 10 s; native sessions die on sleep/wake. Stamp records with a generation so stale outputs after `reset` are dropped. Traces to 1.9, 1.2 point 4, 8.3 items 2 and 10.
12. **The browser host needs fallbacks the ABI must allow for.** No WebCodecs at all on Firefox for Android; no audio codecs in Safari 16.4 to 18.x; AV1 in Safari only with hardware; HEVC in Chrome only with platform decoders; AAC gaps on Firefox/Linux. A config that probes as unsupported must be a clean, cheap answer so the guest can fall back to its own software decoder (Nauta already carries FFmpeg H.264 and AAC, [V] PLAN:104-109). Traces to 6.1, 6.2.
13. **Audio: adopt `AudioData` semantics, including the 2026 priming-sample trimming, and plan output separately.** `copyTo` to `f32-planar` is the guaranteed format and is synchronous. WebCodecs has no audio sink and does not run in `AudioWorklet`, so the audio-output half of wasmer-media needs its own page-side piece (ring buffer to a worklet), like wasmer-gui's page half. Traces to 4, 2.3.
14. **WebCodecs cannot carry DRM.** Encrypted chunks are unsupported and the only prototype still requires MSE. If protected content matters, it needs a second, higher-level surface (an MSE/EME-shaped sink that the browser host maps to `<video>` + MSE + EME), not an extension of the codec API. Reserve a field so the codec ABI is not blocked on it. Traces to 7.2.

## Open questions

1. **Guest threading in the browser host.** Does the guest thread that calls `decode` yield to its event loop (JSPI in `wait`), or do codecs live in a separate media worker? This decides latency, where `VideoFrame`s live, and whether a frame handle can be used from any guest thread. Not answerable from specs; needs a spike.
2. **Is a transferred `VideoFrame` still zero-copy when sampled by a `GPUDevice` in another worker**, in Chrome and in Safari 26? Not verified. Measure `copyExternalImageToTexture` cost at 1080p60 and 4K in both.
3. **Which browsers/platforms return `format: null` or NV12 for hardware-decoded frames**, and does `copyTo` in the native format work on those frames? Not verified per platform.
4. **When did the high-bit-depth pixel formats ship** (`I420P10` and friends) in Chrome, Firefox and Safari, and what does a 10-bit HEVC/AV1 hardware frame report? Not verified.
5. **Actual limits**: maximum concurrent hardware decoders and maximum resolution per browser and platform. Only indirect evidence was found (Chromium caps, a VA-API limit of 10 on one device class).
6. **Firefox for Android**: no WebCodecs as of version 160 per caniuse; BCD is inconsistent. Is there a ship date?
7. **Firefox AAC**: MDN's statement that AAC is "not supported in Firefox on any platform" is ambiguous between encode and decode. Needs a direct test, since YouTube's default audio is AAC ([V] PLAN:12).
8. **HDR**: WebCodecs can label PQ/HLG frames, but the copy and WebGPU targets are `srgb`/`display-p3`. What is the end-to-end HDR path in the browser host, and is it in scope for v1?
9. **Should `ImageDecoder` be in wasmer-media at all?** It is a demuxer plus decoder, Safari ships it only in Technology Preview, and guests like WebKit already carry image decoders.
10. **Encoder scope for v1.** The request says decode and encode. The encoder adds the `decoderConfig`-on-change metadata, SVC, alpha side data and per-codec options. Which of these does the first consumer need?
11. **Error strictness.** WebCodecs closes the codec on any decode error; Nauta's native device drops the bad frame and continues. Which is the portable contract?
12. **The outcome of PR #969** (outputs and flushes after `reset()`), opened 2026-10-08, may change the reset semantics this report describes. Re-check before freezing the ABI.
