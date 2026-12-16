# Prior art: cross-platform media abstraction APIs

Research for the wasmer-media design. Written 2026-11-11. All sources were
fetched on that date; "main"/"trunk"/"master" line numbers are as of then and
will drift.

## How to read this

- **[V]** = verified: read in a primary source today. The citation is right
  there, as `KEY:line` (keys in the table below expand to a URL or a local
  path) or as a URL.
  - `KEY:line` citations were read as raw source with line numbers.
  - URL-only citations (specs and vendor documentation pages) were read
    through a page-extraction tool, so they have no line numbers and the
    wording here is a paraphrase of the extraction. Treat them as one notch
    weaker than a line-numbered read.
- **[I]** = inferred or from memory, not checked today.
- Nothing is quoted at length; API names, field names and numbers are given
  exactly.

### Source keys

| Key | Expands to |
|---|---|
| `CR/<path>` | `https://raw.githubusercontent.com/chromium/chromium/main/<path>` |
| `FX/PDM.h` | `https://raw.githubusercontent.com/mozilla-firefox/firefox/main/dom/media/platforms/PlatformDecoderModule.h` |
| `cubeb.h` | `https://raw.githubusercontent.com/mozilla/cubeb/master/include/cubeb/cubeb.h` |
| `FF/<path>` | `https://raw.githubusercontent.com/FFmpeg/FFmpeg/master/<path>` |
| `SDL/<path>` | `https://raw.githubusercontent.com/libsdl-org/SDL/main/<path>` |
| `PA/portaudio.h` | `https://raw.githubusercontent.com/PortAudio/portaudio/master/include/portaudio.h` |
| `miniaudio.h` | `https://raw.githubusercontent.com/mackron/miniaudio/master/miniaudio.h` |
| `AOSP/<path>` | `https://raw.githubusercontent.com/aosp-mirror/platform_frameworks_base/main/media/java/android/media/<path>` (a mirror; may lag AOSP) |
| `M3/<path>` | `https://raw.githubusercontent.com/androidx/media/release/libraries/exoplayer/src/main/java/androidx/media3/exoplayer/<path>` |
| `WC-src` | `https://raw.githubusercontent.com/w3c/webcodecs/main/index.src.html` |
| `WC-TR` | `https://www.w3.org/TR/webcodecs/` (W3C Working Draft dated 9 November 2026) |
| `WA-src` | `https://raw.githubusercontent.com/WebAudio/web-audio-api/main/index.bs` (Web Audio API 1.1 Editor's Draft, 6 November 2026) |
| `GPUWEB` | `https://raw.githubusercontent.com/gpuweb/gpuweb/main/spec/index.bs` |
| `WGPU/<path>` | `https://raw.githubusercontent.com/gfx-rs/wgpu/trunk/<path>` |
| `DAWN/stm.md` | `https://raw.githubusercontent.com/google/dawn/main/docs/dawn/features/shared_texture_memory.md` |
| `V4L2-stateful` | `https://docs.kernel.org/userspace-api/media/v4l/dev-decoder.html` |
| `V4L2-stateless` | `https://docs.kernel.org/userspace-api/media/v4l/dev-stateless-decoder.html` |
| `$REFS` | `$SCRATCH/refs` (the wasmer-webgpu and wasmer-gui reference checkouts) |
| `NAUTA` | `<repo root>` |

## 0. The constraints the sibling projects already set

These decide most of section 4, so they come first.

- wasmer-webgpu has one rule: the host never calls into the guest. Callbacks,
  returned strings and mapped pointers are all produced by guest-side shim
  code; the host only answers calls. [V] `$REFS/webgpu/docs/architecture.md:19-28`
- Asynchronous results are **event records** the guest collects with
  `poll(buf, cap)` or a futex-style `wait(..., epoch, ...)`; the host keeps an
  epoch so a wake between "look" and "wait" is not lost. [V]
  `$REFS/webgpu/docs/architecture.md:77-90,117-153`
- Handles are 32-bit `(generation << 24) | (index + 1)`, typed per slot. [V]
  `$REFS/webgpu/docs/architecture.md:101-107`
- The host copies in and out of guest memory and never keeps a pointer. [V]
  `$REFS/webgpu/docs/architecture.md:109-115`
- In the browser, WebGPU results arrive only while the guest is suspended,
  which needs JSPI; GPU objects belong to the worker that created them, so
  handles do not cross guest threads. [V] `$REFS/webgpu/docs/architecture.md:271-273`
- wasmer-gui has the same shape: `wguiInstancePollEvents(instance, buffer,
  capacity, &written)` never blocks; `wguiInstanceWaitEvents(instance,
  timeout, &reasons)` may block and returns `Interrupted` periodically. [V]
  `$REFS/gui/include/wasmer/gui.h:2296-2327`
- In the browser wasmer-gui does **not** need JSPI for input: the page thread
  writes a record into a queue in memory shared with the guest's worker and
  wakes it; no message is posted. One wait blocks the worker for at most 8 ms
  there. [V] `$REFS/gui/docs/architecture.md:239-260`
- Lossy state (motion, size, redraw) is merged in one-element mailboxes so a
  slow guest is not buried; overflow is reported as `EventsLost` followed by a
  resync. [V] `$REFS/gui/docs/architecture.md:45-57`
- wasmer-webgpu provides no external textures on either host yet. [V]
  `$REFS/webgpu/README.md:224-225,233-234`. The browser host has an
  embedder-only `copyExternalImage` hook. [V]
  `$REFS/webgpu/docs/architecture.md:285-286`
- Nauta's current native hardware path is a file device with a V4L2-like
  protocol (32-byte request header on `write`; 64-byte frame header plus NV12
  planes on `pread`), decoding synchronously inside `write` and returning
  frames in decode order. [V] `NAUTA/tools/wasix/browser-page/native-media.rs:1-26`
- Nauta measured the costs this project must remove: in-tab, about 10% of
  frames dropped at 480p60 because each frame is copied through the CPU
  (`copyTo` RGBA, NAPI, Skia, GPU upload); natively, plane upload is about 3%
  of a core and the stated next step is importing the decoder's IOSurface
  planes as textures. [V] `NAUTA/docs/plans/youtube-playback.md:16-18,209-221`

## 1. Chromium `media/`

### Decoder interfaces

- `media::VideoDecoder`: `Initialize(config, low_delay, cdm_context, init_cb,
  output_cb, waiting_cb)`, `Decode(buffer, decode_cb)`, `Reset(closure)`. [V]
  `CR/media/base/video_decoder.h:76-112`
- **Unit of work**: one `DecoderBuffer` in; zero or more `VideoFrame`s out
  through a *separate* repeating `OutputCB`. `DecodeCB` only means "ready for
  another buffer". Output may come before or after the decode callback. [V]
  `CR/media/base/video_decoder.h:32-42,93-95`
- **Threading**: constructed anywhere, then every call on one sequence. [V]
  `CR/media/base/video_decoder.h:25-26`. The decode callback is never run
  re-entrantly from `Decode()`. [V] `CR/media/base/video_decoder.h:89-91`.
  The header asks implementations to run `output_cb` without thread hops
  because that affects frame delivery at high frame rates. [V]
  `CR/media/base/video_decoder.h:71-74`
- **Backpressure**: a bounded number of in-flight decodes,
  `GetMaxDecodeRequests()`. [V] `CR/media/base/video_decoder.h:83-87,123-124`.
  Audio allows exactly one decode in flight. [V]
  `CR/media/base/audio_decoder.h:68-69`
- **Output-side stall is a declared property**: `CanReadWithoutStalling()`
  returns false for decoders with a fixed set of frames. [V]
  `CR/media/base/video_decoder.h:117-121`. `FramesHoldExternalResources()`
  says output frames pin decoder resources. [V]
  `CR/media/base/video_decoder.h:126-129`
- **Drain** is an end-of-stream buffer: all pending frames are output, then
  the decode callback runs. [V] `CR/media/base/video_decoder.h:97-100`
- **Reset** (discard): pending decodes finish or abort with `kAborted`; no
  calls until the closure runs. [V] `CR/media/base/video_decoder.h:36-42,109-112`
- **Mid-stream config change**: an EOS buffer carrying the next config; the
  decoder may skip the drain and answer
  `kElidedEndOfStreamForConfigChange` to avoid being reinitialized. [V]
  `CR/media/base/video_decoder.h:102-105`, `CR/media/base/decoder_buffer.h:133-136,278-281`.
  Otherwise the decoder is re-`Initialize`d, which drops buffered frames. [V]
  `CR/media/base/video_decoder.h:66-68`
- **Low delay** is an init flag: the decoder may not queue frames except for
  reordering, and must fail init if it cannot comply. [V]
  `CR/media/base/video_decoder.h:53-57`
- **Bitstream format** leaks as `NeedsBitstreamConversion()` (AVCC vs Annex B). [V]
  `CR/media/base/video_decoder.h:114-115`
- `DecoderBuffer` carries timestamp, duration, key-frame flag, discard
  padding, a decrypt config and side data, and can wrap shared memory or
  external memory instead of owning a copy. [V]
  `CR/media/base/decoder_buffer.h:108-127,141-150,207-251`
- `media::VideoEncoder`: `Initialize(profile, options, info_cb, output_cb,
  done_cb)`, `Encode(frame, encode_options, done_cb)`, `ChangeOptions`,
  `Flush`. Options include `bitrate`, `keyframe_interval`, `latency_mode`
  (default `Realtime`), `scalability_mode`; per-frame options include a
  `quantizer`. `ChangeOptions` needs a completed `Flush` first unless only
  bitrate/framerate change. [V] `CR/media/base/video_encoder.h:86-136,191-227`

### Frames and the GPU

- `VideoFrame::StorageType`: `OPAQUE` (texture only), `UNOWNED_MEMORY`,
  `OWNED_MEMORY`, `SHMEM`, `DMABUFS` (Linux/ChromeOS), `MAPPABLE_SHARED_IMAGE`. [V]
  `CR/media/base/video_frame.h:79-96`
- Frames are ref-counted; GPU-backed ones are created with
  `WrapSharedImage(..., ReleaseMailboxCB)` and return the image, with a sync
  token, when the last reference goes. Destruction observers exist for
  externally owned memory. [V] `CR/media/base/video_frame.h:99-102,217-235,646-662`
- So the zero-copy path is: decoder output surface → shared image → the
  compositor samples it. CPU access is a different storage type, not a
  different API. [V] for the types (above); [I] for the compositor step.

### Where it runs

- Hardware decoders are hosted out of the renderer process, typically in the
  GPU process, through mojo (`MojoVideoDecoderService` in `MediaService`). [V]
  `CR/media/mojo/README.md:28-36,108-124,259-268`
- Software decoders (FFmpeg, libvpx) run in-process; decoders are tried in the
  order the `RendererFactory` gives and the first that initializes wins. [V]
  `CR/media/README.md:117-121`

### Rendering and sync

- `media::Renderer`: `Initialize`, `Flush(cb)`, `StartPlayingFrom(time)`,
  `SetPlaybackRate`, `SetVolume`, `GetMediaTime()` (any thread),
  `SetLatencyHint`. [V] `CR/media/base/renderer.h:59-112`
- `RendererImpl` takes its `TimeSource` from the audio renderer when there is
  one, else a `WallClockTimeSource`. [V] `CR/media/renderers/renderer_impl.cc:509-512`
- `TimeSource` converts media timestamps to wall-clock times
  (`GetWallClockTimes`), and documents that estimates for far-future
  timestamps may move. [V] `CR/media/base/time_source.h:27-79`
- The audio clock is fed from the device callback:
  `AudioRendererSink::RenderCallback::Render(delay, delay_timestamp,
  glitch_info, dest)` gives the device latency and when it was measured. [V]
  `CR/media/base/audio_renderer_sink.h:31-41`. `AudioClock::WroteAudio(frames_written,
  frames_requested, delay_frames, playback_rate)` models silence (startup
  delay, underflow) so media time stops while silence plays. [V]
  `CR/media/filters/audio_clock.h:22-65`
- The renderer-side sink is itself a **pull over shared memory**: a sync
  socket plus a shared memory segment owned by the browser process, ticked by
  the platform output stream. [V] `CR/media/README.md:128-131`
- Video frame choice is `VideoRendererAlgorithm`: frames are enqueued with
  timestamps, and each compositor tick calls `Render(deadline_min,
  deadline_max, &frames_dropped)`; it prefers an integer cadence, else the
  frame covering most of the interval, else the least-drifted one. [V]
  `CR/media/filters/video_renderer_algorithm.h:28-49,60-76,96-110`
- A second renderer type hands everything to the OS
  (`kMediaFoundation`). In its Direct Composition mode there is no frame with
  accessible data, so the interface grew `OnExternalVideoFrameRequest()` to
  switch modes when a client wants pixels. [V] `CR/media/base/renderer.h:35,121-130`

### MSE

- `ChunkDemuxer` is a demuxer plus buffer manager above the decoders:
  `AddId`, `AppendToParseBuffer`, `ResetParserState`, `SetAppendWindow`,
  `Remove`, `CanChangeType`/`ChangeType`, `EvictCodedFrames`,
  `SetSequenceMode`, `SetDuration`, `MarkEndOfStream`, `GetBufferedRanges`,
  per-stream memory limits. [V] `CR/media/filters/chunk_demuxer.h:81-145,265-455`
- Nothing in it touches a codec; decoders pull from its `DemuxerStream`s. [V]
  `CR/media/README.md:104-115`

### Regrets visible in the headers

- Two callbacks per decode (output and "decode done") with free ordering. [V]
  `CR/media/base/video_decoder.h:93-95`
- A special status to avoid draining on config change. [V]
  `CR/media/base/video_decoder.h:102-105`
- Bitstream packaging leaking to callers. [V] `CR/media/base/video_decoder.h:114-115`
- An OS-owned renderer that later needed a way back to pixels. [V]
  `CR/media/base/renderer.h:121-130`

## 2. Firefox: PlatformDecoderModule / MediaDataDecoder, cubeb

- `MediaDataDecoder`: `Init()`, `Decode(sample)`, `Drain()`, `Flush()`,
  `Shutdown()`, each returning a promise. [V] `FX/PDM.h:540-593`
- **Unit of work**: `Decode` resolves with an **array** of decoded samples,
  possibly empty ("need more input"). One promise carries both "done" and the
  outputs, unlike Chromium. [V] `FX/PDM.h:524-526,542-546`
- **Drain** is called repeatedly until it resolves empty. [V] `FX/PDM.h:565-575`
- **Flush** discards everything and rejects the pending decode promise with a
  "canceled" error; it is the seek primitive. [V] `FX/PDM.h:577-582`
- **Threading**: all calls on the decode task queue; do not block. [V]
  `FX/PDM.h:509-517,538-539`
- **Seek help**: `SetSeekThreshold(time)` lets the decoder drop frames before
  the seek target. [V] `FX/PDM.h:615-622`
- **Format change**: a decoder may say it can be recycled across a resolution
  change (`SupportDecoderRecycling`), which only the Android decoder does. [V]
  `FX/PDM.h:624-633`
- **Bitstream format** leaks as `NeedsConversion()` → `kNeedAVCC`,
  `kNeedAnnexB`, `kNeedHVCC`. [V] `FX/PDM.h:635-647`
- **Capability discovery**: `SupportsMimeType` / `Supports(params)` return a
  `DecodeSupportSet`; the header warns that a positive answer does not
  guarantee creation succeeds. There is an async variant. [V] `FX/PDM.h:414-459`
- `IsHardwareAccelerated(reason)` and `GetProcessName()` expose where and how
  decoding happens. [V] `FX/PDM.h:595-612`
- `MediaFormatReader` drives demuxer → decoder with those promises and owns
  fallback between PDMs. [I]

cubeb (Firefox's audio output library):

- Pull model: `cubeb_data_callback(stream, user, input, output, nframes)`
  returns frames written. The callback must not block and must not call other
  cubeb functions. [V] `cubeb.h:429-453`
- Returning fewer frames than asked puts the stream into **drain** mode: the
  callback is never called again and `CUBEB_STATE_DRAINED` follows. [V]
  `cubeb.h:432-435,443-445,298-301`
- Clock: `cubeb_stream_get_position(stream, &frames)` and
  `cubeb_stream_get_latency(stream, &frames)` (frames between the callback
  taking data and the listener hearing it). [V] `cubeb.h:629-646`
- Latency is requested at stream creation in frames, valid range 1..96000,
  with `cubeb_get_min_latency` to ask what is achievable. [V] `cubeb.h:524-537,588-590`
- Device hot-plug: `cubeb_register_device_collection_changed`. [V] `cubeb.h:473-474,779-782`

## 3. Android MediaCodec and Media3 (ExoPlayer)

### MediaCodec

- **Unit of work**: buffers identified by index. The client obtains an input
  buffer (`dequeueInputBuffer` or `onInputBufferAvailable`), fills it, calls
  `queueInputBuffer`; it obtains an output buffer (`dequeueOutputBuffer` or
  `onOutputBufferAvailable`) and must give it back with
  `releaseOutputBuffer`. [V] `AOSP/MediaCodec.java:529-548`
- **Two driving models** over the same queues: synchronous dequeue with a
  timeout in microseconds (0 returns at once, negative waits forever;
  results include `INFO_TRY_AGAIN_LATER = -1` and
  `INFO_OUTPUT_FORMAT_CHANGED`), and asynchronous callbacks
  (`onInputBufferAvailable`, `onOutputBufferAvailable`,
  `onOutputFormatChanged`, `onError`). [V]
  `AOSP/MediaCodec.java:584-719,3536-3544,4181,4217-4221`
- **Backpressure** is ownership of a finite set of buffers on both sides.
  Holding buffers may stall the codec, and whether it does is device
  dependent. [V] `AOSP/MediaCodec.java:550-554`
- **Drain**: `BUFFER_FLAG_END_OF_STREAM` on an input buffer; the flag comes
  back on the last output. No more input until flush or restart. [V]
  `AOSP/MediaCodec.java:727-742`
- **Flush** (discard): all buffer indices become invalid. In asynchronous
  mode the codec stays stopped until `start()` is called again, and callbacks
  already in flight carry indices that must be discarded. [V]
  `AOSP/MediaCodec.java:2761-2780`
- After a flush the first input must be a key frame, and if the flush came
  before the first output the codec-specific data must be sent again. [V]
  `AOSP/MediaCodec.java:829-834,880-883`
- **Format change**: only decoders with `FEATURE_AdaptivePlayback`, and only
  when decoding onto a Surface, accept a new size mid-stream; the new
  parameter sets go in-band with the key frame and the client gets
  `INFO_OUTPUT_FORMAT_CHANGED` before the first new-size frame. Without it, a
  format change needs stop → configure → start. [V]
  `AOSP/MediaCodec.java:819-827,866-904`
- **GPU path**: decode onto a `Surface`. Output buffers are then not
  accessible at all. Each one is rendered or dropped by
  `releaseOutputBuffer(id, render)` or released for a specific time with
  `releaseOutputBuffer(id, timestampNs)`. [V] `AOSP/MediaCodec.java:123-134,744-765`
- A Surface may drop frames it cannot consume in time, or block the decoder,
  depending on `KEY_ALLOW_FRAME_DROP` and the Android version. [V]
  `AOSP/MediaCodec.java:770-779`
- **Capabilities**: `MediaCodecInfo.CodecCapabilities.isFormatSupported`,
  `getMaxSupportedInstances`, `getSupportedPerformancePoints`,
  `areSizeAndRateSupported`, and feature strings such as
  `FEATURE_LowLatency`. [V] `AOSP/MediaCodecInfo.java:658-825,1050,1255,2546-2554`.
  Low latency is a format key, `KEY_LOW_LATENCY`. [V] `AOSP/MediaFormat.java:388`
- `BUFFER_FLAG_DECODE_ONLY` marks input whose output is never delivered
  (pre-roll after a seek). [V] `AOSP/MediaCodec.java:1780-1799`.
  Nauta's device has the same flag. [V] `NAUTA/tools/wasix/browser-page/native-media.rs:15-16`

Tunneled playback (`https://source.android.com/docs/devices/tv/multimedia-tunneling`):

- Compressed video goes through the hardware decoder straight to the display;
  code below the framework chooses which frame to show when. [V]
- The clock is the audio track (Android 5+) or a tuner's PCR/STC (Android 11+);
  audio blocks carry timestamps in an inline header. [V]
- Listed costs: video stalls when audio underruns because the audio clock
  stops; muted audio must still be written; first-frame-before-audio is a
  special parameter; fewer GPU effects (blur, rounded corners in PiP). [V]

### Media3 / ExoPlayer

- A `Renderer` is driven by `render(positionUs, elapsedRealtimeUs)`, called
  repeatedly from one playback loop; it must return quickly and not block when
  it cannot progress. [V] `M3/Renderer.java:709-735`
- At most one renderer may supply the `MediaClock`. [V] `M3/Renderer.java:490-499`.
  `MediaCodecAudioRenderer` is that renderer: it implements `MediaClock` and
  reads `audioSink.getCurrentPositionUs(...)`. [V]
  `M3/audio/MediaCodecAudioRenderer.java:121,551,1220`
- Without one, `DefaultMediaClock` uses a `StandaloneMediaClock` (system
  time). [V] `M3/DefaultMediaClock.java:44-74,96-118,136-138`
- `AudioSink` is a **push** interface with a queryable clock:
  `handleBuffer(buffer, presentationTimeUs, accessUnitCount)` returns whether
  the buffer was consumed in full, and the same buffer must be offered again
  if not; `getCurrentPositionUs(sourceEnded)` is the position;
  `handleDiscontinuity()`, `flush()`, `playToEndOfStream()` are the control
  points; `onUnderrun(bufferSize, bufferSizeMs, elapsedSinceLastFeedMs)` and
  `onPositionDiscontinuity()` are reported. [V]
  `M3/audio/AudioSink.java:49-62,86-109,687-760,901`
- The video renderer decides per output buffer whether to release it for a
  time, skip it, drop it, or try again later
  (`VideoFrameReleaseControl`, `skipOutputBuffer`, `dropOutputBuffer`,
  `maybeDropBuffersToKeyframe`). [V]
  `M3/video/MediaCodecVideoRenderer.java:147,222,740,1587-1599,2066-2079`

## 4. FFmpeg libavcodec

- `avcodec_send_packet` / `avcodec_receive_frame` decouple input and output:
  send, then receive in a loop until `AVERROR(EAGAIN)`. One input may yield
  zero, one or several outputs. [V] `FF/libavcodec/avcodec.h:95-123`
- **Backpressure**: `send` returns `EAGAIN` when output must be read first. [V]
  `FF/libavcodec/avcodec.h:149-156,2396-2397`
- **The contract that makes polling safe**: `EAGAIN` on one side implies the
  other side will not return `EAGAIN`; both at once is an invalid state; the
  state may not flip by itself. The API explicitly has no notion of time. [V]
  `FF/libavcodec/avcodec.h:158-177`
- **Drain**: send NULL, receive until `AVERROR_EOF`; then
  `avcodec_flush_buffers()` is required before decoding again. [V]
  `FF/libavcodec/avcodec.h:136-147`
- Naming trap: here "flushing" in prose means draining, while
  `avcodec_flush_buffers` discards. [V] `FF/libavcodec/avcodec.h:136,146-147`
- **Reordering** is the decoder's job; frames come out in presentation order
  with `has_b_frames` giving the reorder depth. [V] `FF/libavcodec/avcodec.h:708-713`
- **Format change and hardware**: callbacks on the context. `get_format` is
  called to pick a pixel format (and set up `hw_frames_ctx`); `get_buffer2`
  lets the caller allocate frames. [V] `FF/libavcodec/avcodec.h:777,1223,1441-1499`
- **Hardware frames**: `AVHWFramesContext` is a pool of GPU frames with a
  `sw_format`. Some device types need a fixed pool size set up front
  (`initial_pool_size`) that cannot grow. [V] `FF/libavutil/hwcontext.h:109-190,213`
- Getting pixels: `av_hwframe_transfer_data(dst, src, flags)` copies to or
  from system memory; `av_hwframe_map(dst, src, flags)` maps a hardware frame
  into another representation, with `AV_HWFRAME_MAP_READ/WRITE/OVERWRITE/DIRECT`. [V]
  `FF/libavutil/hwcontext.h:419,530-546,589`
- Device types span `VAAPI`, `VIDEOTOOLBOX`, `D3D11VA`, `D3D12VA`, `DRM`,
  `MEDIACODEC`, `VULKAN` and more, one header each. [V] `FF/libavutil/hwcontext.h:28-43`
- Regret: `get_format`/`get_buffer2` are callbacks into the caller in the
  middle of decoding; the hardware frame pool size is a guess the caller must
  make. [V] for the mechanisms above; the judgment is [I].
- FFmpeg decodes H.264 fast enough in Wasm to be a real fallback: 1080p at
  135 fps on one thread and 449 fps on four (Cranelift, Apple M-series). [V]
  `NAUTA/docs/plans/youtube-playback.md:131-141`

## 5. V4L2 memory-to-memory, stateful and stateless

Stateful decoder (`V4L2-stateful`):

- Two independent buffer queues: OUTPUT takes bitstream, CAPTURE gives frames;
  `QBUF`/`DQBUF` on each. [V]
- No 1:1 mapping: one OUTPUT buffer may give no CAPTURE buffer or several, and
  several may give one. Timestamps are copied from input to output. [V]
- CAPTURE buffers come out in display order. [V]
- **Resolution change**: a `V4L2_EVENT_SOURCE_CHANGE` event; the last old
  frame is flagged `V4L2_BUF_FLAG_LAST`; the client must reallocate the
  CAPTURE queue. [V]
- **Drain**: `V4L2_DEC_CMD_STOP`, then dequeue until the buffer flagged
  `LAST`; dequeuing past it fails with `EPIPE`. The separate EOS event is
  deprecated in favour of the flag. [V]
- **Seek**: `STREAMOFF` then `STREAMON` on OUTPUT; pending input is dropped;
  decoding resumes at the next resume point. The client must not seek across
  an SPS/PPS change. [V]
- The client is told the minimum number of CAPTURE buffers
  (`V4L2_CID_MIN_BUFFERS_FOR_CAPTURE`) and allocates that plus its own
  pipeline depth. [V]

Stateless decoder (`V4L2-stateless`):

- The client parses the bitstream, keeps the decoding state, and supplies the
  parsed headers and reference list with every frame through the Request API.
  Frames come back in decode order. [V]

## 6. WebCodecs (as an API shape; the browser backend is another report)

- `VideoDecoder`: `configure`, `decode`, `flush` (a promise; emits all pending
  outputs), `reset`, `close`; output and error are callbacks given at
  construction. [V] `WC-TR` §4
- After `configure` and after `flush`, the next chunk must be a key chunk. [V] `WC-TR` §4.5
- **Backpressure is advisory**: `decodeQueueSize` and a `dequeue` event.
  Calls made while the codec is saturated wait in the control message queue;
  nothing is refused. [V] `WC-TR` §4.3-4.6
- Outputs are in presentation order. [V] `WC-TR` §4.5
- `VideoFrame` and `AudioData` have `close()`; `VideoFrame` has `clone()`;
  both are `Transferable`; every interface is exposed in `Window` and
  `DedicatedWorker`. [V] `WC-src:304,660,1024,1400,2901-2915,3430-3456`
- The spec tells authors to close output frames at once, because not doing so
  (or waiting for garbage collection) can stall decoding. [V] `WC-TR` §4.5 note
- `HardwareAcceleration` is `no-preference` / `prefer-hardware` /
  `prefer-software`. [V] `WC-src:2375-2378`
- Sample formats include planar and interleaved variants (`f32-planar`);
  pixel formats include `I420` and `NV12`. [V] `WC-src:3275-3283,4603-4629`
- `isConfigSupported(config)` returns a promise. [V] `WC-TR` §4.5
- WebCodecs has no clock, no renderer, no demuxer and no audio output. [I]
  (by design; not re-read today)

## 7. GStreamer, as the cautionary tale

- Sync is by running time against a pipeline clock. The pipeline picks the
  clock provider by walking from sinks to sources, which in playback favours
  the audio sink, because the sound card's sample clock is the one that cannot
  be slaved. [V] `https://gstreamer.freedesktop.org/documentation/application-development/advanced/clocks.html`
- When the provider goes away the application gets `CLOCK_LOST` and is
  expected to go to PAUSED and back to PLAYING to pick another. [V] same page
- Latency is negotiated with a query across all sinks and distributed as an
  event. [V] same page
- `appsrc`, the "just push buffers" element, has: `need-data`, `enough-data`
  and `seek-data` signals; `max-bytes`, `max-buffers`, `max-time`,
  `min-percent`, `block`, `leaky-type`, `stream-type`, `is-live`, `format`,
  `emit-signals` properties; and three push variants. [V]
  `https://gstreamer.freedesktop.org/documentation/app/appsrc.html`
- Caps negotiation, dynamic pads and `decodebin3` auto-plugging are the rest
  of the cost of generality. [I]
- The lesson is not that the ideas are wrong (audio-sink clock, push with
  need/enough signals are both right) but that every one of them is an
  option, so every application re-derives a working combination. [I]

## 8. OpenMAX IL / Codec2, Vulkan Video

- Vulkan Video is deliberately low-level: the application handles parsing,
  resource management and synchronization, session parameter objects hold
  SPS/PPS, decoded pictures and the DPB are `VkImage`s. The stated reason is
  broad silicon-vendor adoption, with convenience left to layers above. [V]
  `https://www.khronos.org/blog/an-introduction-to-vulkan-video` (April 2021)
- That is the same division as V4L2 stateless (section 5). [V] `V4L2-stateless`
- **Why this is wrong for wasmer-media**: every backend we must sit on takes
  whole access units and manages references itself (WebCodecs [V] `WC-TR` §4;
  MediaCodec [V] `AOSP/MediaCodec.java:136-144`; VideoToolbox and Media
  Foundation [I]). A stateless API cannot be implemented on a stateful
  backend, while the reverse is routine (FFmpeg's VA-API and Vulkan hwaccels [I]).
  A stateless ABI would also make every guest carry H.264/HEVC/AV1/VP9
  parsers and expose each codec's reference model in the header. [I]
- OpenMAX IL: component/port state machines, tunnelling between components,
  and buffer-ownership rules that vendors implemented inconsistently; Android
  introduced Codec2 as its replacement around Android 10. [I] (the Android
  Codec2 documentation page I tried returned 404; not verified today)

## 9. Audio output libraries

| | Model | Callback rules | Clock | Hot-plug |
|---|---|---|---|---|
| cubeb | pull callback | non-blocking; no cubeb calls; short return = drain [V] `cubeb.h:429-435` | position + latency in frames [V] `cubeb.h:629-646` | collection-changed callback [V] `cubeb.h:779-782` |
| miniaudio | pull callback `ma_device_data_proc(device, out, in, frameCount)`; frame count may vary [V] `miniaudio.h:6857-6894` | real-time thread | [I] | notifications `started/stopped/rerouted/interruption_began` [V] `miniaudio.h:6778-6781` |
| PortAudio | pull callback **or** blocking `Pa_WriteStream` with `Pa_GetStreamWriteAvailable` [V] `PA/portaudio.h:838,883-887,1198` | [I] | callback gets `outputBufferDacTime` and `currentTime`; `Pa_GetStreamTime`; `PaStreamInfo.outputLatency` [V] `PA/portaudio.h:703-710,1075,1120` | none [I] |
| SDL3 | **push** into `SDL_AudioStream` (`SDL_PutAudioStreamData`), device pulls and mixes bound streams; optional "get" callback to top up [V] `SDL/include/SDL3/SDL_audio.h:27-41,1504,1939-1960` | callback may run on any thread, under the stream lock [V] `SDL/include/SDL3/SDL_audio.h:1928-1932` | **none**: only `SDL_GetAudioStreamQueued` bytes; the header has no latency, timestamp or position call (0 matches) [V] `SDL/include/SDL3/SDL_audio.h:1729` | default device follows the system and streams migrate without the app noticing [V] `SDL/include/SDL3/SDL_audio.h:62-68` |
| Chromium sink | pull, `Render(delay, delay_timestamp, glitch_info, dest)` [V] `CR/media/base/audio_renderer_sink.h:38-41` | real-time | delay + timestamp per callback, modelled by `AudioClock` [V] `CR/media/filters/audio_clock.h:22-65` | `GetOutputDeviceInfoAsync` [V] `CR/media/base/audio_renderer_sink.h:95-108` |
| Media3 `AudioSink` | **push**, `handleBuffer` returns "not consumed" [V] `M3/audio/AudioSink.java:732-752` | caller's loop | `getCurrentPositionUs` [V] `M3/audio/AudioSink.java:687-694` | [I] |
| Web Audio | pull, `AudioWorkletProcessor.process()` on the rendering thread | see below | see below | `setSinkId`, `sinkchange` |

Web Audio specifics (`WA-src`, Editor's Draft 6 November 2026):

- `AudioContext` and `AudioWorkletNode` are `[Exposed=Window]` only; they do
  not exist in a Worker. `AudioWorkletProcessor` is exposed only in the
  worklet scope. [V] `WA-src:808-809,1489-1490,10988-10989,11277-11278`
- The render quantum is 128 frames by default; Web Audio 1.1 adds a
  `renderSizeHint` (`"default"`, `"hardware"`, or an integer) and a read-only
  `renderQuantumSize`. [V] `WA-src:787-794,1644-1655,2402-2405,2998`
- 128 frames is 2.67 ms at 48 kHz and 2.9 ms at 44.1 kHz (arithmetic). Chrome's
  guidance puts the budget at about 3 ms at 44.1 kHz. [V]
  `https://developer.chrome.com/blog/audio-worklet-design-pattern`
- Clock: `getOutputTimestamp()` returns `AudioTimestamp { contextTime,
  performanceTime }`, the stream position and an estimate of when that
  position was rendered by the device, on the `performance.now()` scale. [V]
  `WA-src:2459-2461`, `https://developer.mozilla.org/en-US/docs/Web/API/AudioContext/getOutputTimestamp`
  (page dated May 2025; listed as widely available since April 2021).
  `outputLatency` and `baseLatency` are separate estimates. [V] `https://webaudio.github.io/web-audio-api/`
- Glitch accounting: `AudioPlaybackStats { underrunDuration, underrunEvents,
  totalDuration, averageLatency, minimumLatency, maximumLatency,
  resetLatency() }`. [V] `WA-src:11861-11871`. Browser support for it is not
  checked here. [I]
- A new context starts suspended and may only start with user activation;
  1.1 also has an `interrupted` state. [V] `https://webaudio.github.io/web-audio-api/`
- Output device: `AudioContext.setSinkId()` and a `sinkchange` event, with a
  `"none"` sink type that renders without a device. [V] same page.
  The Audio Output Devices API adds `HTMLMediaElement.setSinkId()` and
  `MediaDevices.selectAudioOutput()`, which needs transient user activation;
  the empty string is the default device and needs no permission. [V]
  `https://w3c.github.io/mediacapture-output/`
- The recommended bridge from other threads is a ring buffer in a
  `SharedArrayBuffer` with `Atomics`, with a Worker producing and the worklet
  acting only as sink, because messaging allocates and adds latency. If the
  producer falls behind, the stream drops or repeats. [V]
  `https://developer.chrome.com/blog/audio-worklet-design-pattern`

## 10. The Wasm world

- **WASI**: the proposal list has WebGPU at phase 2 and nothing for audio,
  video, media or codecs at any phase. [V]
  `https://github.com/WebAssembly/WASI/blob/main/docs/Proposals.md`.
  Two web searches for a WASI audio/media/WebCodecs proposal found none. [V]
  (negative result; a pre-proposal could exist unlisted)
- **wasi-webgpu** names image and video processing as a use case and puts
  windowing out of scope, pointing at wasi-gfx. [V]
  `https://raw.githubusercontent.com/WebAssembly/wasi-webgpu/main/README.md` lines 47, 52
- **wasi-gfx**: a `graphics-context` interface used to connect WebGPU or a
  frame buffer to a surface; a 2026 announcement says it is being deprecated
  and that surface and frame-buffer move to a `wasi-gfx:` namespace. [I]
  (secondary write-ups only; the current WIT was not read)
- Neither has anything for importing a video frame. [I]
- **Emscripten OpenAL** is implemented on Web Audio and only makes progress
  when the program yields to the browser's main loop; loops that wait for
  audio state never finish; audio cannot start before user input. [V]
  `https://emscripten.org/docs/porting/Audio.html`
- **SDL3 on Emscripten** plays through a `ScriptProcessorNode` created on the
  context. [V] `SDL/src/audio/emscripten/SDL_emscriptenaudio.c:256-272`.
  That node runs its callback on the main thread, so a busy main thread
  glitches audio. [I]
- **Emscripten Wasm Audio Worklets** run the program's own Wasm code in the
  audio worklet as a Wasm Worker (`-sAUDIO_WORKLET -sWASM_WORKERS`), 128
  frames a call under Web Audio 1.0; the callback must not block and cannot
  spin. [V] `https://emscripten.org/docs/api_reference/wasm_audio_worklets.html`
- **miniaudio** on the web uses `ScriptProcessorNode` by default and needs
  `-sAUDIO_WORKLET=1 -sWASM_WORKERS=1 -sASYNCIFY` for worklets. [V]
  `miniaudio.h:532-539,3693`
- **libav.js** is FFmpeg's libraries in Wasm behind promise-returning calls,
  in a Worker by default; it has no hardware acceleration and says so, and it
  recommends WebCodecs where available. Video decoding faster than real time
  is described as reachable up to 1080p with threads. [V]
  `https://raw.githubusercontent.com/Yahweasel/libav.js/master/README.md`
- **libavjs-webcodecs-polyfill** implements `VideoDecoder`, `AudioDecoder`,
  `VideoEncoder`, `AudioEncoder` and the data classes on libav.js. Its own
  objects and the browser's cannot be mixed; conversion (`toNative`,
  `fromNative`) copies; color spaces and cropping are not implemented; its
  README says video struggles. [V]
  `https://raw.githubusercontent.com/ennuicastr/libavjs-webcodecs-polyfill/master/README.md`
- **ffmpeg.wasm** is the `ffmpeg` command line in a Worker with a virtual file
  system: a transcoder, not a playback API. [I]

External textures:

- **WebGPU**: `importExternalTexture()` from an `HTMLVideoElement` or a
  `VideoFrame`. One made from a `VideoFrame` expires when, and only when, the
  frame is closed; if the frame is dropped unclosed, the external texture
  keeps it alive until garbage collection, which can stall the decoder. [V]
  `GPUWEB:5561-5579`. An external texture binding may be implemented with up
  to three sampled textures, a sampler and a uniform buffer. [V] `GPUWEB:5530-5532`
- **wgpu**: `ExternalTexture` arrived in v27.0.0 (2025-10-01), then DX12
  only. [V] `WGPU/CHANGELOG.md:1585,1750`. On trunk the feature
  `EXTERNAL_TEXTURE` lists DX12 and Metal, and calls the implementation
  in progress. [V] `WGPU/wgpu-types/src/features.rs:748-762`. Vulkan is not
  listed. The latest release in the changelog is v30.0.1 (2026-08-21). [V]
  `WGPU/CHANGELOG.md:417`
- wgpu's descriptor is explicit where WebGPU's is opaque: one to three plane
  textures (`Rgba`, `Nv12`, `Yu12`), a 4×4 `yuv_conversion_matrix`, a 3×3
  `gamut_conversion_matrix`, source and destination transfer functions, and a
  sample transform. [V] `WGPU/wgpu-types/src/texture/external_texture.rs:9-87`
- wgpu on the web: unreleased trunk adds `Device::import_external_texture`
  for an `HTMLVideoElement` or `VideoFrame`, without a copy. [V]
  `WGPU/CHANGELOG.md:43,219`
- **Dawn**: `SharedTextureMemory` imports IOSurface, DXGI shared handle,
  D3D11 texture, dma-buf, AHardwareBuffer and others; textures made from it
  are only usable between `BeginAccess` and `EndAccess`, which carry shared
  fences for cross-API synchronization, and only one texture has access at a
  time. [V] `DAWN/stm.md`
- Nauta today uploads planes as R8 / R8+RG8 textures from a pool and lets
  Skia Graphite convert (`wrapYUVTextures`). [V]
  `NAUTA/docs/plans/youtube-playback.md:187-191`

## 11. Games and consoles

Game engines mostly avoid the question: they ship a software decoder
(Bink, or FFmpeg/libvpx/dav1d behind an engine wrapper) that returns YUV
planes for the engine to upload, and play audio through the engine mixer,
with the mixer's sample clock as the master. Console SDKs expose
vendor-specific hardware decoders with fixed frame pools. Nothing there adds
a shape not already covered above. [I]

## 12. Comparison

### Codec I/O

| Axis | Chromium `media::` | Firefox PDM | MediaCodec | libavcodec | V4L2 stateful | WebCodecs |
|---|---|---|---|---|---|---|
| Unit of work | `DecoderBuffer` → n `VideoFrame` | sample → array of outputs | buffer index in → buffer index out | packet → n frames | OUTPUT buffer → n CAPTURE buffers | chunk → n frames |
| Driving model | callbacks on one sequence | promises on one task queue | sync dequeue with timeout, or callbacks | sync calls, no time | ioctls + events (+ `poll` [I]) | callbacks on the event loop |
| Backpressure | `GetMaxDecodeRequests`, `CanReadWithoutStalling` | one promise at a time | finite buffers on both sides | `EAGAIN` | finite queues | advisory `decodeQueueSize`; unbounded queue |
| Output order | presentation [I] | presentation [I] | presentation [I] | presentation | display | presentation |
| Drain | EOS buffer | `Drain()` until empty | EOS flag, echoed on output | send NULL → `EOF` | `CMD_STOP` → `LAST` flag | `flush()` promise |
| Discard (seek) | `Reset(cb)` | `Flush()` | `flush()` (+`start()` if async) | `avcodec_flush_buffers` | `STREAMOFF/ON` on OUTPUT | `reset()` |
| Format change | EOS + next config, optional elision; else re-init | recycle if supported | in-band + `FORMAT_CHANGED`, Surface + adaptive only | `get_format` callback; self-describing frames | `SOURCE_CHANGE` event, client reallocates | `configure()` again, key frame next; self-describing frames |
| Frame ownership | ref-count + release callback | ref-count | index, explicit release | ref-count (`AVFrame`) | client-owned buffers, requeue | `close()`, `clone()`, GC as backstop |
| GPU path | shared image / dma-buf storage types | [I] | Surface, release-at-time | hw frames ctx, map/transfer | dma-buf [I] | `importExternalTexture`, `copyExternalImageToTexture` |
| Capability | try in order; config lists [I] | `Supports()` → set, non-binding | `isFormatSupported`, performance points, instance limits | `avcodec_get_hw_config` | format enumeration [I] | `isConfigSupported()` promise |
| Who owns the clock | audio renderer's `TimeSource`, else wall clock | audio [I] | the app; or hardware in tunneled mode | n/a | n/a | n/a |

Rows marked [I] in a cell are from memory; all other cells are the [V] facts
of sections 1-6.

### What "flush" means

| System | Emit everything pending | Throw everything away |
|---|---|---|
| WebCodecs | `flush()` | `reset()` |
| MediaCodec | EOS flag | `flush()` |
| libavcodec | send NULL ("flushing" in the docs) | `avcodec_flush_buffers()` |
| Firefox | `Drain()` | `Flush()` |
| Chromium | EOS buffer | `Reset()` |
| V4L2 | `V4L2_DEC_CMD_STOP` | `STREAMOFF` |

All [V], sections 1-6. The word "flush" has both meanings in shipping APIs.

## 13. Shapes that recur in every successful design (requirements)

1. **Stateful codecs.** Access unit in, picture out; the codec owns parsing,
   references and reordering. Chromium, Firefox, MediaCodec, libavcodec, V4L2
   stateful and WebCodecs all present this. (Sections 1-6.)
2. **Input and output are decoupled.** No design assumes one output per
   input. (FFmpeg `avcodec.h:122-123`; V4L2; Chromium `video_decoder.h:93-95`.)
3. **Output in presentation order, timestamps passed through.** (Section 12.)
4. **Bounded input with an explicit "not now".** `EAGAIN`, a decode-request
   limit, or finite buffers. WebCodecs is the exception and compensates with a
   counter and an event. (Section 12.)
5. **Bounded output with explicit return.** Decoded frames pin scarce
   decoder or GPU resources, and every API has an explicit give-back:
   `releaseOutputBuffer`, `close()`, the release-mailbox callback, requeueing
   a CAPTURE buffer. Each documents that holding frames stalls the decoder.
   (MediaCodec `:550-554`; WebCodecs §4.5 note; Chromium
   `video_decoder.h:117-121`; FFmpeg `hwcontext.h:177-190`.)
6. **Two distinct stream operations: drain and discard**, plus "the next
   input after either must be a key frame". (Section 12; WebCodecs §4.5;
   MediaCodec `:829-834`.)
7. **Frames describe themselves** (size, visible rect, format, color), so a
   mid-stream change does not need the consumer to re-read global state.
   (WebCodecs; FFmpeg; Chromium `VideoFrame`.) Where a separate event exists
   it is ordered before the first new frame (MediaCodec `:896-899`).
8. **Three ways to consume a frame**: sample it on the GPU without a copy,
   copy it to a GPU texture, read it back to memory. (Chromium storage types;
   FFmpeg map/transfer; MediaCodec Surface vs ByteBuffer; WebCodecs
   `importExternalTexture` / `copyExternalImageToTexture` / `copyTo`.)
9. **Capability answers are advisory**; configuration can still fail, and
   fallback (hardware → software) belongs to a layer that can try again.
   (Firefox `PDM.h:414-415`; Chromium `README.md:119-121`.)
10. **The audio device is the master clock when audio plays; otherwise a
    monotonic system clock.** Video is slaved by choosing or timing frames.
    (Chromium `renderer_impl.cc:509-512`; Media3 `DefaultMediaClock`;
    GStreamer clocks page.)
11. **The audio clock is a (position, time) pair plus latency**, not a queue
    depth, and it accounts for silence. (Chromium `Render(delay,
    delay_timestamp)` and `AudioClock`; Web Audio `getOutputTimestamp`;
    PortAudio `outputBufferDacTime`; cubeb position + latency.)
12. **Across a thread or process boundary, audio is a ring buffer in shared
    memory**, whatever the public API looks like. (Chromium
    `README.md:128-131`; Chrome's worklet pattern; SDL3 streams.)
13. **The sync policy lives with the consumer of the clock, not in the
    codec.** Chromium's cadence algorithm and Media3's release control are
    separate from decoders. (Sections 1, 3.)
14. **Hardware decoders run outside the untrusted code's process.**
    (Chromium mojo README; Firefox `GetProcessName`.)

## 14. Mistakes to avoid

| # | Mistake | Who made it | Evidence |
|---|---|---|---|
| 1 | Making the client parse bitstreams and manage the DPB | Vulkan Video, V4L2 stateless | [V] section 8, `V4L2-stateless` |
| 2 | One word, "flush", for both drain and discard | MediaCodec vs WebCodecs vs FFmpeg | [V] section 12 |
| 3 | Unbounded input queue with advisory backpressure | WebCodecs | [V] `WC-TR` §4.5 |
| 4 | Frame lifetime tied to garbage collection | WebCodecs, WebGPU external textures | [V] `GPUWEB:5574-5579` |
| 5 | Output stall behaviour that depends on the device and is not queryable | MediaCodec | [V] `AOSP/MediaCodec.java:550-554` |
| 6 | Stale outputs after a discard, identified only by convention | MediaCodec async flush | [V] `AOSP/MediaCodec.java:2770-2776` |
| 7 | Discard that needs a second call to resume in one mode but not the other | MediaCodec | [V] `AOSP/MediaCodec.java:2770-2780` |
| 8 | Codec configuration data that must be resent after an early discard | MediaCodec | [V] `AOSP/MediaCodec.java:880-883` |
| 9 | Format change only in one output mode, with a full stop/configure/start otherwise | MediaCodec | [V] `AOSP/MediaCodec.java:826-827,875-877` |
| 10 | Format change that makes the client reallocate the output queue | V4L2 stateful | [V] `V4L2-stateful` |
| 11 | Leaking bitstream packaging (AVCC vs Annex B) to every caller | Chromium, Firefox | [V] `CR/.../video_decoder.h:114-115`, `FX/PDM.h:635-647` |
| 12 | Callbacks into the client in the middle of decoding for format and buffers | FFmpeg `get_format` / `get_buffer2` | [V] `FF/libavcodec/avcodec.h:777,1223` |
| 13 | A hardware frame pool whose size the client must guess up front | FFmpeg hw frames | [V] `FF/libavutil/hwcontext.h:177-190` |
| 14 | Two completion callbacks per decode with free ordering | Chromium | [V] `CR/.../video_decoder.h:93-95` |
| 15 | An audio API with no clock | SDL3 | [V] `SDL/include/SDL3/SDL_audio.h` (0 matches for latency/timestamp/position) |
| 16 | A short write from the audio callback silently ends the stream | cubeb | [V] `cubeb.h:432-435` |
| 17 | Audio that only progresses when the main thread yields | Emscripten OpenAL; SDL on `ScriptProcessorNode` | [V] `https://emscripten.org/docs/porting/Audio.html`; `SDL/src/audio/emscripten/SDL_emscriptenaudio.c:256-272` |
| 18 | Everything optional, so every app assembles its own pipeline | GStreamer | [V] appsrc page (14 knobs for one element) |
| 19 | Clock loss handled by the application restarting playback | GStreamer | [V] clocks page |
| 20 | Host-owned A/V sync with no way to get pixels or apply effects | Android tunneling; Chromium's Media Foundation renderer | [V] tunneling page; `CR/media/base/renderer.h:121-130` |
| 21 | Video that stalls when audio underruns because the only clock stopped | Android tunneling | [V] tunneling page |
| 22 | Polyfill frames that cannot mix with native frames without copies | libavjs-webcodecs-polyfill | [V] its README |

## 15. Which model fits a C ABI of Wasm imports

The guest may be single-threaded, may block, and in the browser the host is
JavaScript around a Worker.

### (a) Codec I/O: non-blocking submit with "would block", outputs as polled event records, one shared wait

Three candidates:

| | Callbacks | Pure send/receive with `EAGAIN` | Submit + polled events + wait |
|---|---|---|---|
| Fits "host never calls the guest" | no ([V] `$REFS/webgpu/docs/architecture.md:19-28`) | yes | yes |
| Works when output arrives later with no further call | yes | **no** | yes |
| Single-threaded guest can sleep until something happens | n/a | no (must spin) | yes |
| One wait covers media, window input and GPU | n/a | no | yes |

- **Callbacks are out at the ABI level.** The sibling rule forbids them, and
  the browser host could not deliver them anyway: a guest that is running or
  blocked does not turn its worker's event loop. A guest-side shim can still
  offer a WebCodecs-like callback API by dispatching polled records, exactly
  as the webgpu shim does for `webgpu.h` callbacks. [V]
  `$REFS/webgpu/docs/architecture.md:117-140`
- **Pure libavcodec-style send/receive is not enough.** Its safety rests on
  the rule that the state never changes with time and never returns `EAGAIN`
  on both sides. [V] `FF/libavcodec/avcodec.h:164-177`. Every backend we
  target breaks that premise: WebCodecs, MediaCodec, VideoToolbox and Media
  Foundation decode asynchronously, so "no output yet, and input is full" is
  a normal state that resolves by itself. [V] for WebCodecs and MediaCodec
  (sections 3, 6); [I] for the Apple and Windows frameworks. The systems that
  face this add a wait: MediaCodec's synchronous mode takes a timeout and
  returns `INFO_TRY_AGAIN_LATER`. [V]
  `AOSP/MediaCodec.java:3536-3544,4181,4217-4221`. V4L2 clients wait with
  `poll` on the device. [I] (the stateful-decoder page read today does not
  describe polling)
- **So: keep the libavcodec/V4L2 status discipline, and add the siblings'
  event queue and wait.**
  - `decode(decoder, chunk)` copies the chunk out of guest memory and returns
    at once: `Ok`, or `WouldBlock` when the bounded input is full (shape 4;
    avoids mistake 3).
  - Outputs, drain completion, errors, "input has room again" and
    configuration results are **event records** read with a non-blocking
    `poll`, and a `wait(timeout)` blocks until a record exists. This is
    `wguiInstancePollEvents` / `wguiInstanceWaitEvents` again. [V]
    `$REFS/gui/include/wasmer/gui.h:2296-2327`
  - The invariant to promise instead of FFmpeg's: *if `decode` returned
    `WouldBlock`, a record will arrive without further calls, unless the guest
    is holding the maximum number of unclosed frames* — and that number is
    stated by the host (shape 5; avoids mistakes 5 and 13).
- **Records, not a second "receive" call per frame,** because the browser
  host can then follow wasmer-gui rather than wasmer-webgpu: put the queue in
  shared memory, have the code that owns the `VideoDecoder` write records and
  `Atomics.notify`, and no JSPI is needed for the guest to learn about a
  frame. [V] that gui does this for input:
  `$REFS/gui/docs/architecture.md:239-247`. [I] that it transfers to media;
  it requires the decoder to live in a context whose event loop is free (see
  implication 4).
- **Ordering of control operations** follows WebCodecs' control message
  queue: `configure`, `decode`, `drain` take effect in call order. [V]
  `WC-TR` §4. `reset` is the exception and takes effect immediately.
- **Stale records after `reset`**: tag every output record with a decoder
  epoch that `reset` increments, so old frames are recognizable by value
  rather than by convention (avoids mistake 6). Frames in stale records still
  need closing; the host can auto-close them when the guest polls past them.
  [I] (design inference)
- **Drain** completes with a record carrying the request's id (like a future
  id in the webgpu ABI [V] `$REFS/webgpu/docs/architecture.md:121-135`), not
  with an in-band empty frame (MediaCodec) or repeated calls (Firefox).

### (b) Audio output: push into a host ring buffer, with a queryable clock

- **Pull into the guest is not available.** It needs the host to call the
  guest (forbidden, section 0), on a real-time thread, within about 3 ms per
  128-frame quantum in a browser ([V] section 9), in an `AudioWorklet` scope
  that exists only on the page side ([V] `WA-src:808-809,1489-1490,11277-11278`)
  while the guest lives in a Worker and may be blocked in a syscall. Every
  pull API also forbids blocking in the callback ([V] `cubeb.h:429-431`;
  Emscripten worklets page).
- **Every system that crosses such a boundary already pushes into a ring.**
  Chromium between renderer and browser process, Chrome's Worker → worklet
  pattern, SDL3's streams, Media3's `AudioSink`, PortAudio's blocking mode.
  [V] section 9, shape 12.
- **The API to copy is Media3's `AudioSink` plus Web Audio's timestamp**:
  - `write(stream, frames, count, &written)` never blocks and may accept
    fewer frames than offered (Media3 `handleBuffer` returning false [V]
    `M3/audio/AudioSink.java:738-741`; PortAudio
    `Pa_GetStreamWriteAvailable` [V] `PA/portaudio.h:887`).
  - `get_timestamp(stream)` returns frames played, the host monotonic time
    that position corresponds to, and the current output latency — the pair
    Web Audio's `getOutputTimestamp` and PortAudio's `outputBufferDacTime`
    give (shape 11). The guest extrapolates between queries, as Chromium's
    `TimeSource` does. [V] `CR/media/base/time_source.h:52-79`
  - Underruns play silence, do **not** end the stream (avoids mistake 16),
    stop the reported position from advancing through the gap (Chromium
    `AudioClock` [V] `CR/media/filters/audio_clock.h:41-45`), and are counted
    (`AudioPlaybackStats` [V] `WA-src:11861-11871`).
  - "Room available again", device change and stream errors are records in
    the same event queue as (a), so a single-threaded guest sleeps in one
    `wait` for audio room, decoded frames and input.
- **Do not copy SDL3's omission**: without a clock call the guest can only
  estimate position from queued bytes, which ignores device latency
  (mistake 15).
- **The clock must not be the only clock.** With no audio track, a paused or
  suspended context, or a browser that has not yet allowed audio to start
  ([V] section 9: contexts start suspended), the guest falls back to the
  monotonic clock, as Chromium and Media3 do (shape 10; avoids mistake 21).

### (c) Frame ownership: typed handles with explicit close, a stated limit, and clone

- **Explicit close is the only option that works on both hosts.** Natively a
  frame pins an IOSurface, a D3D texture or a VA surface from a finite pool;
  in the browser it pins a `VideoFrame`, and the spec itself says garbage
  collection is too late. [V] `GPUWEB:5574-5579`, `WC-TR` §4.5 note. The
  siblings' handles are already typed, generation-tagged 32-bit values where
  a stale handle is a status, not a crash. [V]
  `$REFS/webgpu/docs/architecture.md:101-107`
- **State the limit.** MediaCodec's device-dependent stalls and FFmpeg's
  guessed pool sizes (mistakes 5, 13) both come from not telling the client
  how many frames it may hold. V4L2 does tell it
  (`V4L2_CID_MIN_BUFFERS_FOR_CAPTURE` [V]), and Chromium has
  `CanReadWithoutStalling`. The decoder's "configured" record should carry
  the number of frames the guest may hold open before output stops.
- **`clone` is a reference count**, as in WebCodecs. [V] `WC-src:3455`. A
  compositor that holds the current frame while the player moves on needs it.
- **Closing while the GPU still uses the frame** must be safe: the host keeps
  the backing alive until submitted work that samples it is done, as
  Chromium's release callback carries a sync token ([V]
  `CR/media/base/video_frame.h:99-102`) and Dawn's `EndAccess` exports a
  fence ([V] `DAWN/stm.md`).
- **Everything a guest left open is closed with its instance**, as in
  wasmer-gui. [V] `$REFS/gui/docs/architecture.md:89-90`
- **Ownership on input** is simpler: the host copies the encoded chunk during
  `decode` and keeps no pointer. [V] `$REFS/webgpu/docs/architecture.md:109-112`.
  Chromium's shared-memory `DecoderBuffer` shows the copy can be the only one
  on the way to the decoder. [V] `CR/media/base/decoder_buffer.h:108-127`.
  At YouTube bitrates (a few megabits per second [I]) this copy is noise next
  to a frame copy: a 1080p NV12 frame is about 3.1 MB, 187 MB/s at 60 fps
  (arithmetic).

## Implications for the wasmer-media design

1. **Stateful codec objects only**: access unit in, picture out, host parses
   and reorders. No DPB, slice or parameter-set types in the header.
   (Shape 1; mistake 1; section 8.)
2. **Name the two stream operations `drain` and `reset`, and never use
   "flush".** Both make the next chunk a key chunk. (Section 12 table;
   mistake 2.)
3. **`decode` returns `WouldBlock`; results are event records;
   `poll`/`wait` have the wasmer-gui signatures.** One wait should be able to
   end for media, gui and webgpu events alike; the gui header already says
   its wait is woken for WebGPU events. (Section 15a; [V]
   `$REFS/gui/include/wasmer/gui.h:2317-2318`.)
4. **Browser host: do not depend on the guest worker's event loop for
   outputs.** Put the `VideoDecoder`/`AudioDecoder` where the loop is free (a
   host-owned media worker, or the worker that owns the GPU device), keep
   `VideoFrame`s there, and publish records through shared memory plus
   `Atomics.notify`, as wasmer-gui does for input. JSPI then becomes an
   optimization, not a requirement. (Section 0; section 15a.) WebCodecs is
   available in dedicated workers. [V] `WC-src:304,660`
5. **Frames are handles with `close`, `clone`, and a host-stated maximum of
   open frames per decoder**, reported when configuration completes. The host
   must make "close while the GPU still samples it" safe. (Section 15c;
   mistakes 4, 5, 13.)
6. **Every output record is self-describing** (coded size, visible rect,
   display size, pixel format, color space, timestamp, duration) and carries a
   decoder epoch that `reset` bumps. No separate "format changed" protocol
   that the guest must act on. (Shape 7; mistakes 6, 9, 10.)
7. **Reconfiguration is an ordered `configure` on a live decoder**, with a
   flag for whether pending frames are drained or dropped, so quality switches
   do not tear down the decoder. Nauta already applies a new configuration at
   the next sync sample without closing. (Chromium's elided EOS; [V]
   `NAUTA/docs/plans/youtube-playback.md:146-149`.)
8. **Fix the bitstream packaging in the ABI** to the WebCodecs codec
   registrations (a `description` blob such as `avcC`, and length-prefixed
   samples), and convert in the host where a backend wants Annex B. Do not
   export a `NeedsConversion` query. (Mistake 11.)
9. **Three frame consumers, in this order of preference**: (i) import as a
   WebGPU external texture; (ii) copy/convert into a guest-owned WebGPU
   texture on the GPU; (iii) copy planes to guest memory with a
   caller-supplied layout. (ii) is the universal fallback: in the browser it
   is `copyExternalImageToTexture`, natively a blit. (iii) is what software
   guests and tests need. (Shape 8.)
10. **(i) needs a wasmer-webgpu extension, and it cannot be assumed
    everywhere.** wgpu's `EXTERNAL_TEXTURE` is DX12 and Metal on trunk and
    still marked in progress; Vulkan is absent; the web import path is
    unreleased; wasmer-webgpu offers external textures on neither host today.
    The capability must be queryable per device, and Nauta's Graphite path
    (plane textures + its own YUV conversion) argues for also exposing frames
    as **plane texture views plus conversion matrices** natively, which is
    how wgpu itself models an external texture. (Section 10.)
11. **Frame handles and GPU devices must meet in one place in the browser.**
    GPU objects there are per worker, and `VideoFrame` is transferable; the
    import call must name the device, and the host must be able to move the
    frame to that device's worker. (Section 0; [V] `WC-src:3430`.)
12. **Audio output is push**: `write` that accepts a partial count and never
    blocks, a host ring buffer, `get_timestamp` returning (frames played,
    host monotonic time, latency), an underrun counter, silence on underrun,
    and "room available" / "device changed" / "error" as event records.
    (Section 15b.)
13. **The audio timestamp must be on the guest's monotonic clock.** In the
    browser that means translating from the audio context's time base in the
    host; natively from the device clock. Without this the guest cannot
    relate audio position to its own timers or to display refresh. (Shape 11;
    the translation itself is [I].)
14. **Browser audio needs a page-thread half**, like `gui_page.js`:
    `AudioContext` exists only on `Window`, starts suspended until user
    activation, and its worklet is the only real-time consumer. The stream's
    state (`suspended`, `running`, `interrupted`) must be visible to the
    guest so it can fall back to the system clock instead of stalling.
    (Section 9; mistake 21.)
15. **Default output device follows the system, and the guest is told, not
    asked.** SDL3 and miniaudio migrate streams themselves and report a
    reroute; that is the model. A device change is an event carrying the new
    latency; enumeration and explicit selection can come later
    (`selectAudioOutput` needs a user gesture in browsers). (Section 9;
    mistake 19.)
16. **Sync policy stays in the guest.** The host supplies the audio clock,
    the monotonic clock and (through wasmer-gui) display timing; the guest
    picks frames, as WebCore, Chromium and Media3 all do in their own code.
    Do not build a host-owned "player" as the base API: the two examples of
    it both grew escape hatches or documented limits. (Shapes 10, 13;
    mistake 20.)
17. **Capability queries take a full config and return an advisory answer
    with hardware/software and a performance hint; they are asynchronous**
    (request id → record), because the browser's answer is a promise. The
    host may cache. Failure at `configure` is still possible and arrives as a
    record; choosing a fallback is the guest's job. (Shape 9.)
18. **Decoders are thread-affine; frames are not.** All calls on one decoder
    from one guest thread at a time (Chromium's single sequence, Firefox's
    task queue), while frame handles may be used from the thread that
    composites. (Sections 1, 2.)
19. **Keep the ABI free of in-process assumptions** (handles and copies only,
    which the sibling rules already give), so a native host can move hardware
    decoding to a helper process later. Today Nauta's launcher lets
    VideoToolbox parse page-supplied bitstreams in-process. (Shape 14; [V]
    `NAUTA/docs/plans/youtube-playback.md:121-122`.)
20. **Encoders mirror decoders**: frame in, chunk records out, the same
    `WouldBlock`/`drain`/`reset`, per-frame options (force key frame,
    quantizer), and live changes of bitrate and frame rate without a drain.
    (Chromium `VideoEncoder`, section 1.)
21. **MSE stays above this ABI.** In Chromium it is a demuxer and buffer
    manager with no codec contact, and Nauta already runs WebCore's
    MediaSource in the guest. wasmer-media's MSE inspiration should be
    limited to what the layers below must support for it: cheap
    reconfiguration, decode-only pre-roll, drain/reset, and buffered-ahead
    audio writes. (Section 1 MSE; [V] `NAUTA/docs/plans/youtube-playback.md:14-15`.)
22. **Keep a software path in the guest as the last fallback, outside this
    ABI.** FFmpeg in Wasm already decodes 1080p H.264 at several times real
    time; the polyfill's experience says not to pretend such frames are the
    same objects as host frames. A guest-decoded frame enters the output side
    as plain planes. (Sections 4, 10; mistake 22.)

## Open questions

1. **Where do WebCodecs objects live in the browser host?** A dedicated media
   worker frees the event loop but adds a hop to the worker that owns the GPU
   device; living in the GPU worker removes the hop but ties decode callbacks
   to render load. Needs a measurement, and depends on how the Wasmer JS SDK
   shares its GPU worker. Not verified here.
2. **Can a `VideoFrame` imported in one worker be sampled by a device in
   another without a copy?** Transfer is specified; whether
   `importExternalTexture` after transfer stays zero-copy in Chrome, Safari
   and Firefox was not checked.
3. **External texture or plane textures as the native zero-copy form?**
   wgpu's external texture is DX12 + Metal only and in progress; Skia
   Graphite wants planes. Is one extension to wasmer-webgpu enough for both,
   and what is the Vulkan/VA-API (dma-buf) story in wgpu?
4. **May the audio ring buffer live in guest memory?** It would make `write`
   a `memcpy` with no host call, and an `AudioWorklet` can read a shared
   `WebAssembly.Memory`; but it breaks the sibling rule that the host keeps
   no guest pointer. Alternative: ring in the SDK's own shared memory, one
   import per write.
5. **Accuracy of the browser audio clock.** `getOutputTimestamp` and
   `outputLatency` quality differs between browsers and with Bluetooth
   outputs; `AudioPlaybackStats` support was not checked. What does the host
   report when the estimate is poor?
6. **Is a host-owned presentation tier worth adding later?** (Frames released
   "for time T" to a host compositor, as with `releaseOutputBuffer(id, ns)`,
   so video keeps pace while the guest's main thread is busy; Nauta lists
   that as a cause of drops.) It conflicts with implication 16 unless it is
   strictly optional and frames stay obtainable.
7. **How many open frames can each backend promise?** VideoToolbox, Media
   Foundation, VA-API and Chrome's hardware decoders each have their own pool
   behaviour; the limit in implication 5 needs real numbers per backend.
8. **Encrypted media.** Every surveyed decoder interface carries a decrypt
   config or CDM context. YouTube's standard web playback is clear, but
   premium content is not. Out of scope for v0, or a reserved field now?
9. **Decode-only frames and seek thresholds**: a flag per chunk (MediaCodec,
   Nauta's device) or a threshold on the decoder (Firefox)? The flag is
   exact; the threshold is one call.
10. **Does WASI have unlisted work on audio or media?** Two searches and the
    proposal list found none, which is not proof. Worth one question in the
    WASI community before naming things.
11. **OpenMAX/Codec2 history and the GStreamer `decodebin3` details** in this
    report are from memory; they support no implication on their own, but
    should be verified before being cited elsewhere.
