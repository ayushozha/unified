# Nauta today: the first consumer of wasmer-media and what it needs

Date: 2026-11-11. Research only; no code was changed and nothing was built.

**Tags.** [V] = read in the cited source (path:line or URL right there). [I] = inferred or from memory, not checked.

**Paths.** Relative to the repository root `` unless absolute.
`WK/` abbreviates `third_party/WebKit/Source/WebCore/` (checkout at `aec9d2ad958e`, branch line `webkitglib/2.52` per `docs/summaries/00-project-brief.md:221`).
`REFS/` abbreviates `$SCRATCH/refs/`.

**One correction to the brief.** `src/napi/bindings/media-source-runtime.js` no longer exists in this tree. Its codec half is now native C++ over NAPI in `src/napi/bindings/MediaSourceBindings.cpp:241-549` (the comment at :241-248 says so) [V]. `docs/plans/youtube-playback.md:317` still names the JS file [V].

---

## 1. The current data path

### 1.1 Shared front end (all hosts)

WebCore keeps everything above the codec. The host is a codec provider only.

- **Network.** Segments come through WebCore's own loader (curl, then Wisp in-tab or the launcher proxy natively). The host never fetches media URLs. [V] `docs/research/napi/wasm-media-source-2026-10-01/README.md:10,37-43`; `src/embedder/BibMediaSource.cpp:296-300`.
- **Demux, in the guest.** `FragmentedMP4` (MSE) and `ProgressiveMP4` (`<video src>`) are our own C++ parsers. One track per SourceBuffer; AVC or AAC-LC only. [V] `src/native/media/FragmentedMP4.h:8-16,24-29`, `src/native/media/ProgressiveMP4.h:7-23`.
  - Limits: 32 MiB parser input, 64 MiB SourceBuffer quota, 64 MiB progressive file, 200,000 samples. [V] `FragmentedMP4.h:30`, `BibMediaSource.cpp:179`, `ProgressiveMP4.h:19-20`.
  - Progressive playback buffers the whole file, then parses it; it does not stream. [V] `BibMediaSource.cpp:431-448`.
- **MSE algorithms, in the guest.** WebCore's `SourceBufferPrivate` does coded-frame processing, eviction, seek re-enqueue. `BibSourceBuffer` overrides the six hooks: `appendInternal`, `resetParserStateInternal`, `isReadyForMoreSamples`, `enqueueSample`, `allSamplesInTrackEnqueued`, `flush`. [V] `BibMediaSource.cpp:187-237`.
- **Player.** `BibMSEPlayer` is a `MediaPlayerPrivateInterface` registered under the `HolePunch` engine identifier. [V] `BibMediaSource.cpp:261-277,635`; registration patch `src/patches/webkit-wasix-media-engine.patch:1-25`.
- **Codec seam.** Nine functions, keyed by an integer id (`player*2 + audio`). [V] `src/embedder/BibMediaCodec.h:11-26`, `BibMediaSource.cpp:186`.

  ```
  codecAvailable(audio)            maximumAVCLevel()          presentsLateFrames()
  configureCodec(id, codec, description, sampleRate, channels)
  reconfigureCodec(...)            destroyCodec(id)           codecReady(id)
  decodeSample(id, bytes, pts, duration, sync, display)
  presentCodec(id, seconds, playing)   refreshGPUFrame(id)    drainCodec(id)
  ```
  Callbacks into the player: `mediaSourceCodecEvent(id, failed, ready)`, `mediaSourceCodecGPUFrame`, `mediaSourceCodecFrame` (RGBA bytes), `mediaSourceCodecDropped`, `mediaSourceCodecAudio` (PCM). [V] `src/embedder/BibMediaSource.h:16-23`.
- **Provider selection.** `BibMediaCodec` uses the page realm's WebCodecs when it has them (in-tab), else the guest's `MediaDecoder`. [V] `BibMediaCodec.h:6-10`, `BibMediaCodec.cpp:72,114`.
- **Supported types.** `video/mp4; codecs="avc1.PPCCLL"` (profiles 66, 77, 100; levels 1.0-5.2) and `audio/mp4; codecs="mp4a.40.2"`. Exactly one codec per type. [V] `BibMediaSource.cpp:76-97`.
  - Guest decoding caps at level 4.2 (1080p60); host WebCodecs at 5.2. The reason is the wasm32 heap: larger frames cost tens of MB each. [V] `BibMediaCodec.cpp:94-99`.
  - `changeType` is refused. [V] `BibMediaSource.cpp:180-182`.
- **Clock.** The player's own wall clock: `m_time += (now - lastTick) * rate`, clamped to the end of the buffered range it is in. [V] `BibMediaSource.cpp:519-536`.
  - Ticks come from the display refresh when the embedder has a display link (`BibVideoClock`, a `DisplayRefreshMonitorClient`). [V] `BibMediaSource.cpp:247-260,577-589`; `tools/wasix/browser-page/NativeDisplayRefresh.cpp:299-304,382`.
  - Otherwise a timer: 120 Hz for guest decoders, 60 Hz for host WebCodecs. [V] `BibMediaSource.cpp:562-571`.
  - A 100 ms watchdog re-attaches the display clock when the window changes display. [V] `BibMediaSource.cpp:572-594`.
  - There is no audio clock on WASIX. [V] `docs/plans/youtube-playback.md:47-48`.
- **Presentation.** `presentFrame` stores a `NativeImage`, fills `VideoFrameMetadata`, completes a seek, and either marks the video layer changed or repaints. [V] `BibMediaSource.cpp:394-408`.
  - With video layers on, the retained renderer draws the element's current frame each time it composites. [V] `src/embedder/BibRetainedRenderer.cpp:477-483,2628-2637`; `webkit-wasix-media-engine.patch:27-37`.
  - Video layers are on only for ordinary presentation. Committed scenes (the independent compositor) paint video into tiles. [V] `tools/wasix/browser-page/main.cpp:1498`, `tools/wasix/browser-page/Renderer.cpp:504`, `BibMediaSource.cpp:361-365`.

All of the above runs on one thread: WebCore's main (engine) thread. [V] `BibMediaCodec.h:10` ("Main thread only").

### 1.2 Native macOS, hardware (VideoToolbox)

**Threads.**

| Thread | Work | Source |
|---|---|---|
| Guest main | demux, MSE, `decodeSample`, `presentVideo`, plane upload, compositing | [V] §1.1 |
| Guest decoder thread, one per codec | drains the input queue, talks to the device | [V] `src/native/media/MediaDecoder.h:15`, `MediaDecoder.cpp:278-341,365` |
| Host tokio blocking worker | one `spawn_blocking` per device write; runs VideoToolbox synchronously | [V] `tools/wasix/browser-page/native-media.rs:146-164` |
| VideoToolbox decoder service | parses the page's bitstream outside the Wasm sandbox | [V] `native-media.rs:8-9`, `docs/plans/youtube-playback.md:121-122` |
| wgpu and Metal threads | uploads and presents | [V] `youtube-playback.md:214-215` |

**Transport.** A file device at `/bib-media/h264`, mounted by the launcher. No Wasm imports. [V] `native-media.rs:1-26,36-37`; `tools/wasix/browser-page/native-launcher.rs:921-924`.
- `write`: 32-byte header `{u32 op, u32 flags, i64 pts_us, i64 duration_us, u32 size, u32 0}` plus payload. Ops: 1 configure (`avcC`), 2 decode (length-prefixed NAL units), 3 drain. Flags: 1 key frame, 2 decode only. [V] `native-media.rs:11-20`.
- `pread` at 0: 64-byte frame header `{status, flags (1 BT.709, 2 full range), pts_us, width, height, format (1 = NV12), y_stride, uv_stride, uv_offset, size}`. `pread` at 64: the planes, consumed. [V] `native-media.rs:21-26`.
- Decoding is synchronous: when the write returns, its frames are queued in decode order. [V] `native-media.rs:18-20,339-341`.
- Only macOS mounts it. [V] `native-media.rs:48-50,196-205`.

**Input copies per sample (compressed, tens of KB).**
1. Parser copies the sample out of the append buffer into `EncodedSample::bytes`. [V] `FragmentedMP4.h:17-22`.
2. `MediaDecoder::decode` copies into an `AVPacket`. [V] `MediaDecoder.cpp:378-380`.
3. `HardwareVideoDecoder::request` copies header + payload into one buffer. [V] `src/native/media/HardwareVideoDecoder.cpp:37-45`.
4. `write()` crosses guest memory to a host `Bytes`. [V] it arrives as `Bytes` at `native-media.rs:138`; [I] that this is a copy.
5. `CMBlockBufferReplaceDataBytes` copies into a CoreMedia block. [V] `native-media.rs:327-332`.

**Output copies per frame (NV12, 3.1 MB at 1080p).**
1. VideoToolbox decodes to an IOSurface-backed `420v`/`420f` pixel buffer. When both planes are contiguous in the surface the host hands out the locked range with no copy; otherwise it copies both planes. [V] `native-media.rs:403-409,484-506`.
2. `pread` copies host to guest heap (a fresh `new uint8_t[size]` per frame). [V] `HardwareVideoDecoder.cpp:78-83`.
3. `wgpuQueueWriteTexture` per plane (R8 for Y, RG8 for UV) copies guest heap to wgpu staging. [V] `BibMediaCodec.cpp:179-201`. The staged-upload path copies each row through a scratch row because wgpu's mapped views are write-only. [V] `youtube-playback.md:199-203`.
4. The GPU copies staging to texture. [I]
5. Graphite converts YUV to RGB when it samples (`SkImages::TextureFromYUVATextures`). [V] `src/graphics/GraphiteBackend.cpp:597-619`.

So: two CPU copies of every decoded frame (steps 2 and 3), and the frame lives twice in guest memory budgets (decoder output queue, then plane pool).

**Bounds.** 12 queued video samples (inputs plus outputs), 32 MiB of decoded planes, 8 plane-texture sets in flight. Past 8 sets, playing frames are dropped. [V] `MediaDecoder.cpp:28-30,175-177`; `BibMediaCodec.cpp:51-54,231-232`.

**Order.** VideoToolbox outputs in decode order. The guest inserts each frame into its output queue by pts. [V] `native-media.rs:339-341`, `MediaDecoder.cpp:205-213`.

**Failure handling.**
- A frame that fails to decode is dropped; 30 consecutive failures fail the decoder. [V] `native-media.rs:233-234,361-369`.
- `kVTInvalidSessionErr` or `kVTVideoDecoderMalfunctionErr` (sleep/wake, GPU change): a new session replaces the old one, and decoding waits for a key frame. A replacement that fails before any output fails the decoder. [V] `native-media.rs:301-302,347-360`.
- When the device fails, FFmpeg continues from that sample, concealing until the next key frame. [V] `MediaDecoder.cpp:314-328`.

**Measured.** Windowed 1080p60 H.264, Apple M-series, Cranelift: 21-22% of one core with VideoToolbox plus the video layer, against 14.6% for Chrome (all processes). VideoToolbox itself is about 6%; plane upload about 3%. No drops in steady state. [V] `youtube-playback.md:171-184,209-215`.

### 1.3 Native, software (FFmpeg in the guest)

- FFmpeg 9.0.2, LGPL, H.264 and AAC decoders and parsers only, built for WASIX. [V] `tools/wasix/build-deps.py:40,254`; `tools/wasix/webcore.cmake:221-231`.
- One decoder thread per codec plus 2 FFmpeg frame threads for video. Each extra frame thread delays output by one frame, which a paused seek waits for. [V] `MediaDecoder.cpp:31-34,69-70`.
- `strict_std_compliance = STRICT`, so the decoder reserves the level's maximum reorder depth instead of dropping late frames while it learns it. [V] `MediaDecoder.cpp:71-74`.
- Output: I420, 8-bit 4:2:0 only, at most 4096x4096. The `AVFrame` is kept by reference (no copy inside the guest). [V] `MediaDecoder.cpp:128-145`, `MediaDecoder.h:24-40`.
- Upload: three R8 planes with `wgpuQueueWriteTexture`: one CPU copy per frame. [V] `BibMediaCodec.cpp:31-36,183`.
- Without the GPU plane path the frame is converted to RGBA on the CPU with Wasm SIMD (about 0.4 ms at 1080p). [V] `BibMediaCodec.cpp:213-222`, `MediaDecoder.cpp:86-90`.
- Speed under Wasmer 7.4, Apple M-series, synthetic H.264 High clips: 1080p at 135 fps on one thread with Cranelift, 537 fps on four threads with LLVM. [V] `youtube-playback.md:131-141`.
- CPU for windowed 1080p60: 46-49% of a core, against 21-22% with VideoToolbox. [V] `youtube-playback.md:178-182`.
- Audio: FFmpeg decodes AAC, and the output is discarded up to 180 ms ahead of the clock. Only the timestamp is kept. [V] `MediaDecoder.cpp:42-44,507-514`; `BibMediaCodec.cpp:243-246`.

### 1.4 In-tab (WASIX guest in a Worker, host WebCodecs)

**Threads.** The engine Worker is WebCore's main thread and the page realm. It calls the browser's `VideoDecoder`/`AudioDecoder` through NAPI. [V] `MediaSourceBindings.cpp:241-248,343-352`. The browser decodes in its own processes. [I] Output callbacks arrive as tasks on the engine Worker. [V] `MediaSourceBindings.cpp:299-311`.

**Configuration.** `{codec, description, optimizeForLatency: true}` for video; `{codec, description, sampleRate, numberOfChannels}` for audio. `hardwareAcceleration` is not set. [V] `MediaSourceBindings.cpp:323-329`.

**Input.** Each sample is copied into a new `ArrayBuffer`, then wrapped in an `EncodedVideoChunk` (`type`, `timestamp` and `duration` in microseconds). [V] `MediaSourceBindings.cpp:250,533-546`.

**Readiness.** `state == "configured"` and `frames.size() + decodeQueueSize < 12` (24 for audio). [V] `MediaSourceBindings.cpp:523-532`.

**Decode-only samples.** WebCodecs `decode()` takes only a chunk; there is no decode-only flag. [V] https://www.w3.org/TR/webcodecs/ section 4.5 (fetched 2026-11-11). The provider keeps a set of timestamps and closes those frames on output. [V] `MediaSourceBindings.cpp:256,307,539`.

**Frame to renderer: what actually runs.**
1. `present` picks the latest due frame and calls `uploadFrame`. [V] `MediaSourceBindings.cpp:455-476`.
2. `uploadFrame` calls `importHostVideoFrame`, which first asks `bib_napi_host_video_frame_info_v1`. [V] `MediaSourceBindings.cpp:419-423`, `src/napi/bindings/CanvasBindings.cpp:238-250`.
3. On WASIX that function returns `napi_generic_failure`. [V] `tools/wasix/browser-page/RuntimeBridge.cpp:859-860`. So the GPU import never happens in-tab today.
4. Fallback: `VideoFrame.copyTo` with `format: "RGBA"` into a new `ArrayBuffer` (asynchronous). [V] `MediaSourceBindings.cpp:486-499`.
5. Then copy into Wasm memory. [V] `MediaSourceBindings.cpp:395-402`.
6. Then `SkData::MakeWithCopy` into a raster `SkImage`. [V] `BibMediaSource.cpp:387-393`.
7. Then Skia uploads it to the GPU when it draws. [I]

That is three CPU copies of 4 bytes per pixel plus an upload, with a promise chain between frames (`state->copying` allows one frame in flight). [V] `MediaSourceBindings.cpp:458,475`. At 480p60 it drops about 10% of frames. [V] `youtube-playback.md:16-18`. Arithmetic: 854 x 480 x 4 = 1.64 MB per frame, about 98 MB/s per copy at 60 fps. [I]

**What exists but is not connected.**
- The Emscripten build imported a `VideoFrame` on the GPU: `copyExternalImageToTexture` into an `rgba8unorm` texture (WebGPU), or `texImage2D` (WebGL). [V] `src/napi/runtime-provider.js:553-567,608-621`.
- The WASIX in-tab host has the same bridge for page-canvas `ImageBitmap`s (`bitmapToTexture`, through the WebGPU host's `copyExternalImage`). [V] `tools/wasix/browser-page/worker-host.js:325-343`, `RuntimeBridge.cpp:861-893`.
- wasmer-webgpu's JS host accepts a `VideoFrame` there: "any `GPUCopyExternalImageSource` (an `ImageBitmap`, a canvas, a `VideoFrame`...)", described as "how an embedder hands its guest a frame it decoded". [V] `REFS/webgpu/js/webgpu_host.js:3171-3187`. It is an embedder hook, not a guest ABI.
- The plan is to transfer each `VideoFrame` to the shared GPU worker and copy there. [V] `youtube-playback.md:150-155`.

**Audio.** `AudioData.copyTo` with `format: "f32"` into an `ArrayBuffer`, then into Wasm, then `mediaSourceCodecAudio`. [V] `MediaSourceBindings.cpp:426-454`. On WASIX the PCM is then dropped. [V] `BibMediaSource.cpp:419-423`.
- The Emscripten build had a sink: PCM posted to the page, scheduled on an `AudioContext` with `AudioBufferSourceNode`s, 180 ms ahead, at most 32 packets and 64 nodes, re-anchored when the player's clock differs by more than 120 ms. Audio followed the player's clock, not the reverse. [V] `web/media-pcm-sink.js:6-41`, `BibMediaSource.cpp:409-418,513-514`, `README.md` of the bring-up `:76-81`.

### 1.5 What is missing

| Gap | Evidence |
|---|---|
| Audio output on WASIX, both hosts | [V] `BibMediaSource.cpp:419-423`, `youtube-playback.md:145,167` |
| An audio-driven clock and A/V sync | [V] `youtube-playback.md:47-48`; bring-up README `:79-81` |
| AV1, VP9, HEVC, Opus, WebM, HE-AAC, multiplexed tracks | [V] `BibMediaSource.cpp:76-97`, bring-up README `:66-67`, `MediaDecoder.cpp:350-353` |
| 10-bit, HDR, 4:2:2/4:4:4, alpha; rotation and pixel aspect | [V] `MediaDecoder.cpp:141-145`, `BibMediaSource.cpp:369`, bring-up README `:73` |
| Windows (Media Foundation) and Linux (VA-API) hardware | [V] `native-media.rs:196-205`, `youtube-playback.md:143` |
| Zero-copy frames, native (IOSurface import) and in-tab (`VideoFrame` import) | [V] `youtube-playback.md:150-155,217-221`, `RuntimeBridge.cpp:859-860` |
| Video composited off the main thread (a video node in committed scenes) | [V] `youtube-playback.md:54-55,222-225,281-283` |
| Streaming progressive playback, HLS | [V] `BibMediaSource.cpp:431-448` |
| `changeType`; a cheap decoder reset (a seek destroys and reopens the decoder) | [V] `BibMediaSource.cpp:182,229-237`; `BibMediaCodec.cpp:106-128` |
| Encoders of any kind | [I] none found in `src/native/media/` or `BibMediaCodec.h` |
| Web Audio, MediaStream, WebRTC, EME | [V] the port options set all four OFF: `third_party/WebKit/Source/cmake/OptionsEmscripten.cmake:77,80-82`; the binding inventory lists `AudioContext`, `MediaKeys`, `MediaStream` as unsupported: `src/napi/bindings/coverage.json:18545-18547,22610-22612,22735-22737`. [I] that the WASIX build inherits the same option values (no separate WASIX options file was found) |
| Page-facing WebCodecs decoders natively (only RGBA `VideoFrame` exists) | [V] `tools/wasix/browser-page/README.md:1605-1610` |
| MediaCapabilities | [V] `coverage.json:22460-22462` |

YouTube also stops serving media after about 60 s because its attestation rejects the client. That is engine fidelity, not media, and wasmer-media does not change it. [V] `youtube-playback.md:19-25,79-102`.

---

## 2 and 3. What WebCore needs from a media backend, and which primitive serves each seam

"Today" is the Nauta WASIX build. The last column names the wasmer-media primitive, using working names: **Codec** (decoder/encoder), **Frame** (opaque decoded picture), **FrameToGPU** (frame into a `WGPUTexture`), **AudioOut**, **AudioIn**, **Clock**, **Caps** (capability query), **Capture**, **CDM**.

### 2.1 Checklist

| # | Seam | WebCore interface a port fills | Today | Primitive |
|---|---|---|---|---|
| 1 | Engine registration, `canPlayType`, `isTypeSupported` | `MediaPlayerFactory::getSupportedTypes`, `supportsTypeAndCodecs(const MediaEngineSupportParameters&)`, both synchronous. [V] `WK/platform/graphics/MediaPlayer.h:114-127,892-899` | Hardcoded AVC/AAC table. [V] `BibMediaSource.cpp:637-649` | **Caps**, synchronous |
| 2 | Media element player | `MediaPlayerPrivateInterface`: `load` x3, `play`, `pause`, `seekToTarget`, `currentTime`, `setRateDouble`, `setVolumeDouble`, `setMuted`, `buffered`, `paint`, `nativeImageForCurrentTime`, `videoFrameForCurrentTime`, `videoFrameMetadata`, `videoPlaybackQualityMetrics`, `setPreservesPitch`, `audioOutputDeviceChanged`. [V] `WK/platform/graphics/MediaPlayerPrivate.h:63-74,113-114,147,153-174,205-211,312,336,345` | `BibMSEPlayer`, in the guest | none directly: it is built from **Codec**, **Frame**, **AudioOut**, **Clock** |
| 3 | MSE | `MediaSourcePrivate::addSourceBuffer`; `SourceBufferPrivate::appendInternal`, `enqueueSample`, `isReadyForMoreSamples`, `notifyClientWhenReadyForMoreSamples`, `flush`, `allSamplesInTrackEnqueued`, `canSwitchToType`, `setMinimumUpcomingPresentationTime`. [V] `WK/platform/graphics/MediaSourcePrivate.h:86`, `WK/platform/graphics/SourceBufferPrivate.h:98,179-190` | In the guest; codec provider behind it | **Codec** with back-pressure and a dequeue event |
| 4 | Encoded sample | `MediaSample`: pts, dts, duration, `IsSync`, `IsNonDisplaying`, `IsProtected`, `createNonDisplayingCopy`. [V] `WK/platform/MediaSample.h:77-134` | `BibEncodedSample`. [V] `BibMediaSource.cpp:98-130` | **Codec** input: bytes + pts + duration + key + decode-only (+ protected, later) |
| 5 | Renderer and clock (the newer split) | `AudioVideoRenderer`: `enqueueSample(track, sample)`, `isReadyForMoreSamples`, `requestMediaDataWhenReady`, `play/pause(hostTime)`, `setRate`, `seekTo`, `currentTime`, `performTaskAtTime`, `notifyTimeReachedAndStall`, `flush`, `currentVideoFrame`, `setVolume`, `setOutputDeviceId`, `setCDMInstance`. [V] `WK/platform/graphics/AudioVideoRenderer.h:59-176` | Not used; the player does it by hand | **Codec** + **AudioOut** + **Clock**; this interface is the closest WebCore analogue of the whole of wasmer-media |
| 6 | Video frame object | `VideoFrame`: `createNV12`, `createI420`, `copyTo(span, VideoPixelFormat, layouts)`, `presentationSize`, `pixelFormat`, `colorSpace`, rotation, `copyNativeImage`. [V] `WK/platform/VideoFrame.h:77-134` | `MediaDecoder::Frame` (planes in the guest heap). [V] `MediaDecoder.h:27-38` | **Frame**: opaque handle, metadata getters, `copyTo`, clone, close |
| 7 | Compositing video | `platformLayer()` or `GraphicsLayer::setContentsToVideoElement`; `supportsAcceleratedRendering`. [V] `MediaPlayerPrivate.h:88,236`; `webkit-wasix-media-engine.patch:27-37` | The renderer draws `nativeImageForCurrentTime()`. [V] `BibMediaSource.cpp:360` | **FrameToGPU** |
| 8 | Canvas, WebGL, WebGPU reading video | `nativeImageForCurrentTime`, `videoFrameForCurrentTime`, `paintCurrentFrameInContext`. [V] `MediaPlayerPrivate.h:207-212` | Same `NativeImage` | **FrameToGPU**, and **Frame** `copyTo` for readback |
| 9 | WebCodecs web API | `VideoDecoder::create(codec, Config, OutputCallback)`, `decode(EncodedFrame)`, `flush`, `reset`, `close`; `Config {description, width, height, colorSpace, decoding (hardware), pixelBuffer}`. `VideoEncoder::Config {width, height, useAnnexB, bitRate, frameRate, isRealtime, scalabilityMode}`, `encode(RawFrame, shouldGenerateKeyFrame)`, `setRates`. `AudioDecoder`, `AudioEncoder` (Opus, AAC ADTS, FLAC configs). [V] `WK/platform/VideoDecoder.h:45-85`, `WK/platform/VideoEncoder.h:45-88`, `WK/platform/AudioDecoder.h:39-78`, `WK/platform/AudioEncoder.h:42-95`. A port installs a creator with `setCreatorCallback`. [V] `VideoDecoder.h:76`, `WK/platform/VideoDecoder.cpp:43-73` | Not built. Natively only an RGBA `VideoFrame` | **Codec** (decode and encode) + **Frame** + raw audio data |
| 10 | Web Audio output | `AudioDestination::create({callback, inputDeviceId, numberOfInputChannels, numberOfOutputChannels, sampleRate})`, `start(dispatchToRenderThread)`, `stop`, `framesPerBuffer`, `outputLatency`, static `hardwareSampleRate`, `maxChannelCount`. The device pulls: `AudioIOCallback::render(bus, frames, AudioIOPosition{position, timestamp})`. Render quantum is 128 frames. [V] `WK/platform/audio/AudioDestination.h:49-88`, `WK/platform/audio/AudioIOCallback.h:38-50`, `WK/platform/audio/AudioUtilities.h:35` | `ENABLE_WEB_AUDIO` OFF | **AudioOut** in pull mode, with device rate, channel count, latency, and a (stream position, host time) pair per callback |
| 11 | `decodeAudioData` | `createBusFromInMemoryAudioFile(span, mixToMono, sampleRate)`. [V] `WK/platform/audio/AudioFileReader.h:42`, `WK/Modules/webaudio/AudioBuffer.cpp:90` | absent | **Codec** (audio decode) + a demuxer the consumer brings |
| 12 | Media element into Web Audio | `MediaPlayerPrivateInterface::audioSourceProvider()`; `AudioSourceProvider::provideInput(bus, frames)`. [V] `MediaPlayerPrivate.h:266-268`, `WK/platform/audio/AudioSourceProvider.h:39-50`, `WK/Modules/webaudio/MediaElementAudioSourceNode.cpp:126` | absent | Decoded PCM must be readable by the guest, not only playable by the host |
| 13 | MediaCapabilities | `MediaEngineConfigurationFactory::installFactory({createDecodingConfiguration, createEncodingConfiguration})`, callback-based. [V] `WK/platform/mediacapabilities/MediaEngineConfigurationFactory.h:49-62` | absent | **Caps**: supported, smooth, powerEfficient |
| 14 | Capture (getUserMedia, getDisplayMedia) | `AudioCaptureFactory::createAudioCaptureSource`, `VideoCaptureFactory::createVideoCaptureSource`, `DisplayCaptureFactory::createDisplayCaptureSource`, `CaptureDeviceManager::captureDevices`, `speakerDevices`. [V] `WK/platform/mediastream/RealtimeMediaSourceFactory.h:48-74`, `WK/platform/mediastream/CaptureDeviceManager.h:37` | `ENABLE_MEDIA_STREAM` OFF | **Capture**: device list, open with constraints, frames as **Frame**, PCM through **AudioIn** |
| 15 | MediaStream playback | `MediaPlayerPrivateInterface::load(MediaStreamPrivate&)`. [V] `MediaPlayerPrivate.h:71-73` | empty stub. [V] `BibMediaSource.cpp:309-311` | **FrameToGPU** + **AudioOut** (no codec) |
| 16 | MediaRecorder | `MediaRecorderPrivate::fetchData`, `startRecording`, `stopRecording`. [V] `WK/platform/mediarecorder/MediaRecorderPrivate.h:75-107` | absent | **Codec** (encode); the muxer stays in the consumer |
| 17 | EME | `CDMFactory::createCDM`, `supportsKeySystem`; `CDMPrivate` (configuration, robustness, init data types, `createInstance`); `CDMInstance::initializeWithConfiguration`, `setServerCertificate`, `createSession`; player hooks `cdmInstanceAttached`, `attemptToDecryptWithInstance`, `waitingForKey`. [V] `WK/platform/encryptedmedia/CDMFactory.h:51-52`, `CDMPrivate.h:78-94`, `CDMInstance.h:116-123`, `MediaPlayerPrivate.h:277-282` | `ENABLE_ENCRYPTED_MEDIA` OFF | **CDM**, which needs a host-owned decode-and-render pipeline (see 2.3) |
| 18 | Text tracks | `InbandTextTrackPrivate`; `setTextTrackRepresentation`. [V] `WK/platform/graphics/InbandTextTrackPrivate.h:41-77`, `MediaPlayerPrivate.h:288-290` | none (out-of-band WebVTT is WebCore's own) | none: demux is the consumer's |
| 19 | Fullscreen, Picture-in-Picture | `supportsFullscreen`, `supportsPictureInPicture`, `setVideoFullscreenLayer`, `setVideoFullscreenFrame`, `setVideoTarget`. [V] `MediaPlayerPrivate.h:90-98,117-118,364` | Element fullscreen through wasmer-gui (`wguiWindowSetFullscreen` is imported: `tools/wasix/page/gui-imports.txt`) [V] | Fullscreen: wasmer-gui. PiP: a host-owned video surface; out of scope for v0 |
| 20 | Remote playback (AirPlay, Cast) | `setWirelessPlaybackTarget`, `MediaPlaybackTarget`. [V] `MediaPlayerPrivate.h:220-233`, `WK/platform/graphics/MediaPlaybackTarget.h:43-54` | none | out of scope |
| 21 | Media session, now playing, sleep prevention | `PlatformMediaSessionManager`, `NowPlayingInfo` (files in `WK/platform/audio/`), `setShouldDisableSleep`. [V] `MediaPlayerPrivate.h:320` | none | host policy: an **AudioOut** stream category, and a wake lock (wasmer-gui or wasmer-media) |
| 22 | Audio session, device change | `AudioSession`, `AudioHardwareListener` (files in `WK/platform/audio/`); `audioOutputDeviceChanged`. [V] `MediaPlayerPrivate.h:336` | none | **AudioOut** device list and change event; `setSinkId` maps to a device id |
| 23 | Frame-accurate callbacks | `videoFrameMetadata` (`requestVideoFrameCallback`), `performTaskAtTime`, `playAtHostTime`. [V] `MediaPlayerPrivate.h:329,340-347` | `VideoFrameMetadata` filled with wall time. [V] `BibMediaSource.cpp:401-404` | **Clock**: host monotonic time shared with wasmer-gui's display timing |
| 24 | Animated images through the video decoder | `ImageDecoderAVFObjC`, `ImageDecoderGStreamer` (files listed in `WK/platform/graphics/avfoundation/objc/`, `.../gstreamer/`) [V] | none | **Codec** + **Frame** `copyTo` |

### 2.2 How two full ports split the work

| | Cocoa | GStreamer (WPE, GTK) |
|---|---|---|
| MSE demux | The system: `AVStreamDataParser` for MP4. [V] `WK/platform/graphics/avfoundation/objc/SourceBufferParserAVFObjC.h:85`. WebCore itself for WebM, with libwebm. [V] `WK/platform/graphics/cocoa/SourceBufferParserWebM.h:59-60` | A GStreamer append pipeline: `appsrc`, then `qtdemux` or `matroskademux`. [V] `WK/platform/graphics/gstreamer/mse/AppendPipeline.cpp:200,211,216` |
| Decode | `WebCoreDecompressionSession` (VideoToolbox) inside `VideoMediaSampleRenderer`, or the system layer. [V] `WK/platform/graphics/cocoa/VideoMediaSampleRenderer.h:60,217` | Elements inside the playback pipeline (`playbin3`). [V] `WK/platform/graphics/gstreamer/MediaPlayerPrivateGStreamer.cpp:1706` |
| Clock | `AVSampleBufferRenderSynchronizer`; the video renderer follows a `CMTimebase`. [V] `WK/platform/graphics/avfoundation/AudioVideoRendererAVFObjC.h:269`, `VideoMediaSampleRenderer.h:80-81`. That the audio renderer drives it is [I] | The pipeline clock, read back as `playbackPosition()`. [V] `MediaPlayerPrivateGStreamer.cpp:1643`. That the audio sink provides it is [I] |
| Video render | `AVSampleBufferDisplayLayer` or `AVSampleBufferVideoRenderer`: a system layer the compositor hosts. [V] `AudioVideoRendererAVFObjC.h:313-314` | A GL video sink handing textures to the compositor (`GLVideoSinkGStreamer.cpp`, file listed) [V name; I behaviour] |
| Audio render | `AVSampleBufferAudioRenderer`, one per track. [V] `AudioVideoRendererAVFObjC.h:312` | The pipeline's audio sink [I] |
| Web Audio out | `AudioDestinationCocoa`: an output unit pulls `render(sampleTime, hostTime, frames, ioData)`; a FIFO and resampler adapt to the hardware rate. [V] `WK/platform/audio/cocoa/AudioDestinationCocoa.h:47,57`, `AudioDestinationCocoa.cpp:67,78,115,130`, `WK/platform/audio/AudioDestinationResampler.h:42,59,78` | `AudioDestinationGStreamer`. [V] `WK/platform/audio/gstreamer/AudioDestinationGStreamer.cpp:97,109,114` |
| WebCodecs | libwebrtc-backed on Cocoa. [V] `WK/platform/VideoDecoder.cpp:29,52,92` | `VideoDecoderGStreamer`. [V] `VideoDecoder.cpp:34,54,111` |
| EME | FairPlay through `AVContentKeySession`. [V] file names in `WK/platform/graphics/avfoundation/objc/` | Thunder/OpenCDM decryptor elements. [V] file names in `WK/platform/graphics/gstreamer/eme/` |

Nauta's split is a third one: demux and MSE in WebCore (like Cocoa's WebM path), decode behind a small codec seam, clock and render in the embedder. [V] §1.1. It is the split that needs the least from a host, and the one a WebCodecs-shaped ABI serves directly.

### 2.3 Two tiers fall out of the checklist

- **Tier 1, frames and samples.** Rows 1-16 and 21-24 need only Codec, Frame, FrameToGPU, AudioOut/AudioIn, Clock, Caps, Capture. The guest owns demux, buffering, sync and compositing. This is WebCodecs plus audio and capture devices.
- **Tier 2, a host-owned pipeline.** Rows 17, 19 (PiP) and 20 cannot be built from tier 1: protected frames must not reach the guest, and PiP/AirPlay need a system player object. That needs an MSE-shaped object in the host (append bytes or samples, play, seek, a surface the compositor punches a hole for). Nauta's first media design was exactly this (a host element mirrored from a `HolePunch` player) and listed its costs: z-order, transforms and clips ignored, the Wisp invariant for `src=`. [V] `docs/summaries/analysis-media-playback.md:22-27,44-71`.
  - In a browser host, EME exists only on media elements, not on WebCodecs. [I]
  - Tier 2 is not needed for YouTube or TikTok clear content. [V] they play today through tier-1-shaped code, §1.

---

## 4. What a non-browser consumer needs

| Consumer | What it brings | What it needs from wasmer-media |
|---|---|---|
| **FFmpeg-style player** (ffplay, mpv, VLC) | Its own demuxers, software decoders, filters, sync logic | A decoder that fits `avcodec_send_packet` / `avcodec_receive_frame`: input and output decoupled, EAGAIN-style back-pressure, drain with an end-of-stream marker, reset before resuming. [V] https://ffmpeg.org/doxygen/trunk/group__lavc__encdec.html (fetched 2026-11-11); Nauta's own decoder loop has that shape, `MediaDecoder.cpp:221-246,329-335` [V]. Both `avcC`/`hvcC` and Annex B input. [I] Frames as hardware surfaces with a download path (`copyTo`). Audio out with a queue-depth or latency query, because these players use audio as the master clock. [I] |
| **Game engine through SDL3** | A render loop, its own mixer | SDL3 audio is stream-based: `SDL_OpenAudioDeviceStream`, `SDL_PutAudioStreamData` (push), `SDL_SetAudioStreamGetCallback` (pull), `SDL_GetAudioStreamQueued`, `SDL_PauseAudioDevice`; data is interleaved PCM. [V] https://wiki.libsdl.org/SDL3/CategoryAudio, https://wiki.libsdl.org/SDL3/SDL_GetAudioStreamQueued (fetched 2026-11-11). So AudioOut needs both push and pull, device enumeration, default-device change, recording devices, and low latency (one or two device periods). wasmer-gui already ships an SDL3 video integration (`REFS/gui/integrations/sdl3`, `REFS/gui/docs/mapping-sdl3.md`) [V names]; an SDL3 audio driver over wasmer-media completes it. Video cutscenes need Codec + FrameToGPU into the engine's own `WGPUDevice`. |
| **Transcoder** | Demux, mux, filters | Decode and encode with no window, no GPU device, no audio device, faster than real time. A decoded Frame must feed an encoder without a CPU round trip. Encoder controls: bitrate mode, key-frame forcing, B-frames with dts on output, `avcC` or Annex B output (WebCore's `useAnnexB`, `WK/platform/VideoEncoder.h:48` [V]). `copyTo` for CPU filters. A truthful "hardware or software" answer, and a way to run with no host codecs at all (the guest links its own). |
| **Video conferencing** | Jitter buffer, RTP, its own clock | Capture (camera, microphone, screen) with permission prompts; realtime encode with `setRates`, forced key frames and temporal layers (WebCore models `isRealtime`, `scalabilityMode`, `setRates`: `VideoEncoder.h:50-52,83` [V]); Opus encode and decode (WebCore's `OpusConfig`: `WK/platform/AudioEncoder.h:46-53` [V]); loss-tolerant decode with an explicit "need key frame" signal; low-latency AudioOut and AudioIn on one clock; echo cancellation, which only the host can do because it needs the played signal. [I] |
| **Headless automation** (Nauta's crawler mode) | Layout only | No device and no GPU must still work: Caps answers "unsupported" cheaply, a null AudioOut still advances its clock, and metadata (dimensions, duration) comes from the consumer's demuxer with no codec at all. Nauta's size-only plan wants `preload=metadata` semantics for media. [V] `docs/plans/size-only-media.md:52` |

Common to all four and not Nauta-shaped:
- **No DOM types.** Codec strings in the WebCodecs registry style are fine, but configs must be plain C structs.
- **No demuxers or muxers in the ABI.** Every consumer above brings its own. Nauta does too (§1.1).
- **Encoders are first-class.** Nauta needs none today (§1.5); three of the four consumers do.
- **Push and pull audio.** WebCore's Web Audio wants pull with a host timestamp (row 10). A media element wants push with a position query. SDL3 offers both.
- **Several devices and no device.** Output device selection (`setSinkId`, SDL device ids) and a null device.

---

## 5. Lessons already learned here that the API must respect

### 5.1 "No new Wasm imports": why, and whether it still holds

- **Why.** The hardware decoder was added as a file device so that "the in-tab browser keeps instantiating the same guest; there the device is absent". [V] `youtube-playback.md:109-114`, `native-media.rs:3-6`. A Wasm module with an import the host does not provide cannot instantiate, and one guest binary serves both hosts. [I for the instantiation rule; V for the single binary]
- **Does it hold?** Not as stated. The same guest already imports 198 functions from `wasmer_webgpu_v0`, 27 from `wasmer_gui_v0`, 87 from `napi` and 57 from `napi_extension_wasmer_v0`, and each has a JS host in the tab. [V] `build/wasix/browser-page/imports.json` (read 2026-11-11), `tools/wasix/browser-page/audit.mjs:9-12`.
- **What remains true.** A `wasmer_media_v0` module must be provided by every host the guest runs on, native and JS, even where it can do nothing. Absence of a codec or a device must be a runtime answer, never an instantiation failure. The sibling projects version the module name so that an incompatible binary fails to instantiate with a reason. [V] `REFS/webgpu/README.md:213-216`, `REFS/gui/include/wasmer/gui.h:29`.
- **What the file device cost.** A blocking write per sample, two reads and one full copy of the planes per frame, and no way to pass a GPU surface. [V] §1.2.

### 5.2 CPU copies cost frames

- In-tab RGBA through the CPU: about 10% of frames dropped at 480p60. [V] `youtube-playback.md:16-18`.
- Native, FFmpeg frames converted to RGBA on the CPU: 6 of 60 frames dropped per second at 1080p60. Moving to YUV planes on the GPU: 0. [V] `youtube-playback.md:177-178`.
- Plane upload is still about 3% of a core at 1080p60, and removing it is the first item on the native list. [V] `youtube-playback.md:212-221`.
- Wasmer host-call transitions are about 8% of YouTube's boot work. [V] `youtube-playback.md:278-280`. A media ABI must cost a constant, small number of calls per frame.

### 5.3 Frames presented by the main thread are dropped when it is busy

- 197-248 frames dropped in YouTube's first 12 s after the fixes, against 8 in Chrome; the cause is long main-thread tasks. [V] `youtube-playback.md:267-273,281-283`.
- The fix is a video node the independent compositor draws. That compositor runs on another guest thread. [V] `youtube-playback.md:222-225`.
- In the browser host a guest's threads cannot share GPU objects. [V] `REFS/webgpu/README.md:225-226`. Nauta works around it with a shared GPU owner worker. [V] `src/patches/wasmer-webgpu-browser-shared-owner.patch` (file present), `youtube-playback.md:151-152`.
- Consequence: a Frame handle and a decoder's output queue must be usable from a guest thread other than the one that feeds the decoder.

### 5.4 Decode order and presentation order

- VideoToolbox, called synchronously, outputs in decode order; the guest sorts by pts. [V] `native-media.rs:339-341`, `MediaDecoder.cpp:205-213`.
- WebCodecs requires output "in the order they expect to be presented". [V] https://www.w3.org/TR/webcodecs/ section 4.5, note on `decode()`.
- FFmpeg outputs in presentation order but drops late frames unless the reorder depth is known up front. [V] `MediaDecoder.cpp:71-74`.
- A bounded queue smaller than the reorder depth deadlocks unless consuming an input also signals "send more". [V] `MediaDecoder.cpp:291-293`.
- The guest-side sort is a heuristic: a frame that arrives after a later one was shown is counted as a drop. [V] `MediaDecoder.cpp:453-458`.

### 5.5 Quality switches mid-stream

- Each sample carries its format; a new configuration is applied at the first sync sample that uses it, without closing the decoder; frames of the previous configuration stay queued. [V] `BibMediaSource.cpp:192-200,213-227`, `MediaDecoder.h:53-56`.
- A delta sample of the other configuration at a splice is dropped, not decoded. [V] `BibMediaSource.cpp:218-221`.
- WebCodecs does this by queuing `configure()` in order. [V] `MediaSourceBindings.cpp:354-365`. The hardware path finishes the old session, then opens a new one. [V] `MediaDecoder.cpp:304-312`.
- Frames change size mid-stream, so every Frame carries its own dimensions and layout; the plane pool is rebuilt on change. [V] `BibMediaCodec.cpp:168-171`.

### 5.6 Sleep/wake and device loss

- VideoToolbox invalidates sessions across sleep/wake or a GPU change; the host replaces the session and resumes at a key frame. [V] `native-media.rs:301-302,347-360`.
- If the hardware path dies, software continues from the same sample. [V] `MediaDecoder.cpp:324-327`.
- The renderer's GPU device can be replaced. The shown frame is uploaded again to the new device (`refreshGPUFrame`), and the plane pool is keyed by device. [V] `BibMediaCodec.cpp:47-49,168-171,253-259`; `MediaSourceBindings.cpp:501-507`.
- Safari has stalled GPU command processing for 26.9 s after a wake. [V] `docs/research/safari-gpu-wake-recovery.md:8-14`.
- Consequence: a Frame must outlive the device it was last imported into, and a decoder must report "waiting for a key frame" rather than fail.

### 5.7 Smaller lessons

- **Decode-only samples are needed** (seek preroll, `IsNonDisplaying`). VideoToolbox has `kVTDecodeFrame_DoNotOutputFrame`; WebCodecs has nothing, and the timestamp-set emulation breaks on duplicate timestamps. [V] `native-media.rs:341`, `MediaSourceBindings.cpp:307,539`; [I] the duplicate-timestamp failure.
- **Seek needs a cheap reset.** Today a seek destroys and reopens the decoder, which on the hardware path is a new VideoToolbox session. [V] `BibMediaSource.cpp:229-237`, `BibMediaCodec.cpp:112`.
- **Capability answers steer the site.** "Players pick what is advertised": YouTube takes H.264 480p (itag 135) or 1080p60 (itag 299) because that is all the engine claims. [V] `BibMediaCodec.cpp:96-97`, `youtube-playback.md:12,31-35`.
- **Present on the display refresh.** A free-running timer beats against the refresh: some frames are never shown and others repeat. [V] `BibMediaSource.cpp:247-250`.
- **Late frames.** While playing and less than two frame intervals behind, show the oldest due frame and catch up; further behind, jump and count drops. [V] `MediaDecoder.cpp:464-473`.
- **Frame lifetime ends at the last GPU use, not at present.** Skia returns a plane set to the pool only after its final GPU use. [V] `BibMediaCodec.cpp:35-36,203-207`, `GraphiteBackend.cpp:612-618`.
- **Decoded frames do not fit in wasm32.** 1080p is about 3 MB a frame; the guest holds at most 32 MiB of them and refuses streams above level 4.2. [V] `MediaDecoder.cpp:29-30`, `BibMediaCodec.cpp:94-99`.
- **Decoder events arrive on another thread.** `Notify` runs on the decoder thread and is forwarded to the main run loop; a generation counter discards events of a replaced decoder. [V] `BibMediaCodec.cpp:74-85,115-118`.
- **The bitstream is attacker-controlled and the OS decoder parses it outside the sandbox.** [V] `native-media.rs:7-9`. There is already a switch for software only (`BIB_MEDIA_CODECS=software`) and one for no device (`BIB_MEDIA_HARDWARE=0`). [V] `youtube-playback.md:127-130`.
- **In the tab, completions need the Worker's event loop.** The engine Worker idles in a JSPI-suspended wait so that GUI events, timers and WebGPU completions can end it. [V] `docs/research/browser-scheduling-and-threads-2026-10-19.md:151-167`. WebCodecs output callbacks are tasks on the same loop. [V] `MediaSourceBindings.cpp:299-311`.

---

## Implications for the wasmer-media design

1. **Ship a `wasmer_media_v0` import module that every host provides, with capabilities as runtime answers.** The "no new imports" rule is obsolete (the guest already imports three sibling modules) but its purpose is not: one guest binary, every host. (§5.1)
2. **Make the core a WebCodecs-shaped codec object, with four additions WebCodecs lacks.** (a) a decode-only flag per sample (§5.7); (b) `configure` as an ordered control message that keeps earlier frames (§5.5, already WebCodecs behaviour); (c) an explicit "key frame required" event after session loss (§5.6); (d) a synchronous capability query (item 3). Keep `flush`, `reset`, `close`, `decodeQueueSize` and the dequeue event as they are (§5.4, rows 3 and 9).
3. **Capabilities must be answerable synchronously.** `supportsTypeAndCodecs` is synchronous (row 1) while WebCodecs `isConfigSupported` and MediaCapabilities are promise-based (row 13). The host should expose a table probed at instance creation (codec, profile, level, maximum size, hardware or software, decode and encode) plus an asynchronous precise query. The table must be truthful per host, since sites pick streams from it (§5.7).
4. **Output is in presentation order, by contract.** The host does the reordering (it knows the stream's reorder depth). Guests should not need `MediaDecoder::queue`-style sorting. (§5.4)
5. **Decoded video is an opaque, reference-counted Frame handle that stays on the host.** Metadata by getters: coded and visible size, format (at least I420, NV12, P010, RGBA/BGRA), colour primaries, transfer, matrix, range, rotation, timestamp, duration. Pixels reach the guest only through an explicit `copyTo(format, rect, layout)`. This removes copies 2 and 3 of §1.2, the 32 MiB budget and the level 4.2 cap (§5.7).
6. **Frame into WebGPU is a wasmer-webgpu extension, not a codec function.** Two forms: (a) copy into a guest `WGPUTexture` (maps to `copyExternalImageToTexture` in the browser, an IOSurface/DXGI/dmabuf blit natively); (b) import as a `WGPUExternalTexture` or per-plane textures for zero copy with YUV sampling in the guest's shader. wasmer-webgpu has the type and says neither host provides external textures yet (`REFS/webgpu/README.md:224,233`; `REFS/webgpu/include/webgpu/webgpu.h:233-235`) [V]; its JS host already has `copyExternalImage` for a `VideoFrame` (§1.4). Form (a) alone already removes every CPU copy in-tab.
7. **Frames must be usable on a second guest thread and must survive device replacement.** Needed for a compositor-thread video node (§5.3) and for re-import after device loss (§5.6). In the browser host that means the JS host moves `VideoFrame`s to where the `GPUDevice` lives (the shared GPU owner), not the guest.
8. **Audio output is a device stream with both push and pull, and it is a clock.** Pull: the host calls for N frames with a (stream position, host monotonic time) pair, which is exactly `AudioIOCallback::render` (row 10) and SDL3's get-callback. Push: write PCM, query queued frames and output latency (media element, ffplay). In a Wasm guest "pull" has to be a wait on a dedicated guest thread or a ring buffer the host drains, since the host cannot call into the guest at interrupt time. [I] Float32 interleaved and planar, device rate and channel count, device list, default-device change, a null device.
9. **Give the clock one definition shared with wasmer-gui.** Audio position and video present times must be expressed in the same host monotonic time that `wguiInstanceGetTime` and display timing use (`tools/wasix/page/gui-imports.txt` imports `wguiInstanceGetTime`) [V]. Nauta then replaces its wall-clock `m_time` with the audio stream position when a track has audio, and keeps display-refresh pacing for video (§1.1, §5.7).
10. **Events are polled, and they wake the guest's existing wait.** No host-to-guest callbacks. A decoder or audio event should end `wguiInstanceWaitEvents` the way WebGPU events do (`WGUIWaitReasons_Woken`, `REFS/gui/include/wasmer/gui.h:1024-1027`; `REFS/webgpu/docs/architecture.md:279-283`) [V], and carry a generation so events of a destroyed decoder are ignored (§5.7).
11. **The JS host must not depend on the feeding thread returning to its event loop.** Either the guest waits with JSPI (as wasmer-gui does) or the decoders live in a host-owned Worker and report through shared memory. Decide this once for decoders, audio worklets and capture. (§5.7)
12. **Recover inside the host, report honestly.** Session invalidation, hardware-to-software fallback and per-frame decode errors are handled by the host; the guest sees "frame dropped", "key frame required", or "decoder failed", and can ask whether the decoder is hardware-backed. A guest may always fall back to its own software decoder. (§5.6, §1.2)
13. **Let the embedder restrict what parses untrusted bitstreams.** A policy on the host builder (hardware allowed, software-in-host allowed, none) keeps today's `BIB_MEDIA_CODECS` and `BIB_MEDIA_HARDWARE` switches meaningful. (§5.7)
14. **Encoders, capture and audio input belong in v0's shape even if hosts implement them later.** Nauta needs none today, but WebCore's seams (rows 9, 14, 16) and three of four other consumers do; adding them later must not change the Frame or audio-buffer types. (§4)
15. **Leave demux, mux, MSE buffering and text tracks to the guest.** Nauta has its own parsers and WebCore's MSE; FFmpeg and SDL consumers bring theirs. "Inspired by MSE" should mean the codec object accepts MSE's realities (decode-only preroll, in-band reconfiguration, drain then resume at a key frame), not that the ABI contains `SourceBuffer`. (§1.1, §2.2, §4)
16. **Reserve, do not build, a tier-2 host pipeline for EME, PiP and AirPlay.** Reserve a "protected" sample flag and keep Frame opaque so a later host-owned player/surface object can exist without breaking tier 1. (§2.3)

**What Nauta would delete or replace when wasmer-media exists** (for sizing the first integration):
- `tools/wasix/browser-page/native-media.rs` and `src/native/media/HardwareVideoDecoder.{h,cpp}`: replaced by the native host.
- `MediaSourceBindings.cpp:241-549` (the NAPI WebCodecs provider): replaced by the JS host.
- `BibMediaCodec.cpp` plane pool and uploads (`:31-55,156-237`): replaced by Frame import.
- FFmpeg in the guest becomes an optional fallback rather than the default non-macOS path.
- `BibSourceBuffer`, `BibMSEPlayer`, both MP4 parsers and the pacing logic stay.

## Open questions

1. **Where does the reorder buffer live when the host is asked for low latency?** Presentation-order output (implication 4) adds delay for streams with B-frames. Should a decoder config carry `optimizeForLatency` as WebCodecs does, and what does Nauta's MSE path want? It sets it to true today (`MediaSourceBindings.cpp:327`) [V]; whether that is right for YouTube's B-frame streams is unchecked.
2. **Pull audio in a Wasm guest.** Is a dedicated guest thread blocked in a host wait acceptable for Web Audio's 128-frame quantum, or does the host need a shared ring buffer it drains itself? No measurement exists here. In the browser host, an AudioWorklet reading a SharedArrayBuffer ring is the obvious shape. [I]
3. **Zero-copy import per platform.** Which native handle does wasmer-webgpu's default backend (wgpu) accept: IOSurface on Metal, a shared DXGI/D3D11 texture on Windows, dmabuf on Vulkan? Its README says external textures are missing natively (`REFS/webgpu/README.md:233`) [V]; the per-plane-texture route is not verified against wgpu.
4. **Frame colour handling in the browser copy path.** `copyExternalImageToTexture` converts to RGB with the browser's choice of matrix and colour space. Is that acceptable for HDR and wide gamut, or must v0 already expose `importExternalTexture`? Browser support for `importExternalTexture` with a `VideoFrame` was not checked per browser (MDN lists it as not Baseline, https://developer.mozilla.org/en-US/docs/Web/API/GPUDevice/importExternalTexture, fetched 2026-11-11) [V].
5. **Thread affinity of Frames in the browser host.** `VideoFrame` can be transferred between Workers [I], but the guest's threads are separate Workers and the GPU device lives in a shared owner. Does a Frame handle name an object in one host-owned Worker (and every use is a message), or is it transferred on demand?
6. **Does the JS host decode in the engine Worker or its own Worker?** Today it is the engine Worker, in the page realm, which also makes the decoder objects reachable by page script unless captured early (`MediaSourceBindings.cpp:832-846` captures intrinsics) [V]. A host-owned Worker isolates them but adds a hop per sample.
7. **How much of `AudioVideoRenderer` should Nauta adopt?** WebCore's newer interface (row 5) is the natural home for Codec + AudioOut + Clock, and would replace hand-written sync in `BibMSEPlayer`. Whether the pinned `webkitglib/2.52` line lets a non-Cocoa port use it was not checked.
8. **Software codecs: in the host, in the guest, or both?** A Linux server host with no VA-API still has to answer for H.264/AAC. Shipping FFmpeg in the native host has licence and patent implications that this report did not research; today the LGPL build lives in the guest (`tools/wasix/build-deps.py:40,254`) [V].
9. **Capture permissions and echo cancellation.** Nothing in this repository exercises them; the requirements in §4 for conferencing are from memory.
10. **Whether YouTube serves this client anything but H.264.** Advertising VP9 or AV1 through a truthful Caps table changes which streams YouTube and TikTok pick, and at which resolutions. Which codecs each site prefers per resolution in late 2026 was not checked. [I]
