# What Nauta's own Emscripten build did for media, and what was learned

Date: 2026-11-11. Research only: nothing was built, run or changed. Every claim
is read from this repository or from the Emscripten 6.0.0 checkout under
`third_party/emsdk`; no web source was needed.

**Tags.** [V] = read in the cited source. [I] = inferred from what was read.

**Paths** are relative to the repository root. `EM/` abbreviates
`third_party/emsdk/upstream/emscripten/`. A citation of the form
`file@commit:line` is a file as it was at that commit (`git show commit:file`),
used where the Emscripten-era code has since been rewritten or its evidence
files deleted. "The design" is `docs/plans/wasmer-media.md`.

**Two corrections to the brief, up front.**

1. The Emscripten build never used `importExternalTexture` to get a `<video>`
   to the screen. It used `copyExternalImageToTexture` into an ordinary
   `rgba8unorm` texture (Graphite) or `texImage2D` (WebGL). That is the
   design's own "copy form". [V] `src/napi/runtime-provider.js:563-565,584`.
2. `BibMediaPlayer` is not the path YouTube played through. It is an earlier,
   audio-only bridge to a host `Audio()` element. YouTube and every `<video>`
   went through a second engine, `BibMSEPlayer` in `BibMediaSource.cpp`, with
   WebCodecs and a Web Audio PCM sink. [V] `src/embedder/BibMediaPlayer.cpp:271-273,505-508`,
   `src/embedder/BibMediaSource.cpp:261-264`.

---

## 0. In one page

- **Audio had two generations.** June: a guest `<audio>` mirrored to a detached
  host-page `Audio()` element fed a Blob (`BibMediaPlayer`, behind `?media=1`).
  October: decoded PCM from the browser's `AudioDecoder` posted to the page and
  scheduled as `AudioBufferSourceNode`s on one `AudioContext`
  (`web/media-pcm-sink.js`). Neither used an AudioWorklet, a SharedArrayBuffer
  ring or a pull callback. Web Audio for guest pages was compiled out. [V] §1.
- **Audio was never the clock.** The guest advanced its own wall clock on a
  60 Hz timer and told the sink where it was. The sink never reported a
  position back. [V] §1.3.
- **No listening test and no A/V offset measurement are recorded.** The
  evidence for "sound" is `AudioContext.state === 'running'` and a count of
  scheduled nodes, in headless Chromium started with
  `--autoplay-policy=no-user-gesture-required`. [V] §1.4.
- **Video reached the GPU with no `copyTo` from 2026-10-08**, in both threading
  modes, because the decoder, the renderer's `GPUDevice` and the engine all
  lived in one worker whose event loop turns every frame. There was no frame
  transfer between workers at all. [V] §2.
- **WASIX lost that** because the import functions are stubs there, the
  renderer's device is no longer a JS object in the guest's worker, and
  wasmer-webgpu has no way to mint a guest handle for a host-made texture.
  [V]/[I] §2.4.
- **Budgets that existed:** 12 video / 24 audio units across decoder queue plus
  held outputs; one frame in flight to the renderer; one shown frame kept open
  for device loss; 3 spare textures; 180 ms of audio lookahead, 32 packets, 64
  nodes; a presenter credit window that was 1, then 3, then 1 again. [V] §3.
- **No dropped-frame number exists for media on Emscripten.** The counter was
  added on WASIX on 2026-10-22. The one Emscripten-era number that behaves like
  one is audio: in the pthread YouTube run 32 of 256 PCM packets were never
  started. [V]/[I] §3.4.

---

## 1. How the Emscripten build played audio

### 1.1 Sequence of decisions

| Date | Commit | Step |
|---|---|---|
| 2026-06-11 | (7c8f153, per handoff) | Tier A1: `web/media-stub.js`, fake `Audio`/`HTMLVideoElement` globals that fail honestly, so Discord's bundle stops crashing. [V] `docs/summaries/handoff-2026-06-11-site-support-perf.md:312-329` |
| 2026-06-11 | | Tier A2: `ENABLE_VIDEO=ON` with zero media engines: real elements, `canPlayType() == ""`. [V] `third_party/WebKit/Source/cmake/OptionsEmscripten.cmake:70-76` |
| 2026-06-12 | 74b6a6c3 | M-A: `BibMediaPlayer`, guest `<audio>` mirrored to a host `Audio()`. [V] commit message |
| 2026-06-12 | 14e71802 | Media bytes fetched by the engine over Wisp and pushed as a Blob; `BIB_PTHREAD` toggle. [V] commit message |
| 2026-10-01 | cd25903a | WebCore MSE in Wasm, WebCodecs provider, PCM sink. YouTube Shorts play. [V] `docs/research/napi/wasm-media-source-2026-10-01/README.md:1-6,108-115` |
| 2026-10-02 | b1a80479 | `<video src>` progressive MP4, `requestVideoFrameCallback`, `VideoFrame` adapters for page WebGPU. [V] `docs/research/napi/webgpu-2026-10-02/video-url/README.md:1-38` |
| 2026-10-08 | 8416f6cb, fd3102eb | Graphite renderer; decoded `VideoFrame`s imported on the GPU, no `copyTo`. [V] `docs/research/graphite-webcore-backend-2026-10-08.md:158-165` |
| 2026-10-22/23 | b7f8df83 | WASIX media engine; PCM dropped on WASIX. [V] `docs/plans/youtube-playback.md:40-48` |
| 2026-11-10 | 1583b1b0 | The provider's JS (`media-source-runtime.js`) rewritten as native C++ over NAPI. [V] `src/napi/bindings/MediaSourceBindings.cpp:241-248` |

Guest Web Audio, MediaStream and EME were never built:
`ENABLE_WEB_AUDIO`, `ENABLE_MEDIA_STREAM`, `ENABLE_ENCRYPTED_MEDIA` are `OFF`.
[V] `OptionsEmscripten.cmake:77,80,82`. So the question "does a pull callback
work" was never put to this code base.

### 1.2 Generation 1: `BibMediaPlayer`, a host `Audio()` element (M-A)

**What it is.** A `MediaPlayerPrivateInterface` that decodes nothing. Its
header says it in one line [V] `src/embedder/BibMediaPlayer.h:5-7`:

> "This engine makes audio actually play by mirroring state to a host-page
> Audio() element ...: the host does fetch + decode + clock, the engine does
> DOM semantics + events."

**Why it was chosen then** [V] `docs/summaries/analysis-media-playback.md:15-20,72-73`:

> "Decoding media IN wasm (ffmpeg-class) is rejected out of hand: huge binary,
> huge CPU, and the host browser three feet away already has every codec,
> hardware-accelerated."
>
> "Audio has neither problem — no paint, no rect. The bridge is nearly free
> once state mirroring exists."

**Exactly what it does.**

- *Registration.* One hunk in WebCore's `buildMediaEnginesVector()` behind
  `#if defined(__EMSCRIPTEN__)`, gated at run time on `?media=1`. Without the
  flag nothing registers. [V] `BibMediaPlayer.h:9-15`, `BibMediaPlayer.cpp:520-526`.
- *Types.* Audio containers only (`audio/mpeg`, `audio/mp4`, `audio/aac`,
  `audio/ogg`, `audio/wav`, `audio/x-wav`, `audio/webm`, `audio/flac`),
  filtered by the host's answer. MSE and MediaStream are refused.
  `hasVideo()` is `false`, `naturalSize()` is empty, `paint()` is empty.
  [V] `BibMediaPlayer.cpp:271-273,284,488-517`.
- *Capability answers* come from the host: `new Audio().canPlayType(type)`,
  by a **synchronous** proxy to the page thread (`MAIN_THREAD_EM_ASM_INT`),
  cached per full content-type string because "supportsType runs for every
  `<source>` candidate". [V] `BibMediaPlayer.cpp:95-108`, `web/browser.html:632-639`.
- *Bytes.* The engine downloads the whole resource through the guest network
  stack (curl, Wisp, guest cookies), accumulates it (cap 64 MiB), copies it to
  a `malloc` block, and the page thread slices it out of the shared heap into
  a `Blob` and sets `el.src = URL.createObjectURL(blob)`. Download before
  play; no streaming. [V] `BibMediaPlayer.cpp:72-81,170-180,190-219,374-376`,
  `web/browser.html:666-674`.
  - The first version let the host element fetch the URL itself. The owner
    caught it the same day ("everything must be under wisp") and it was
    replaced. [V] `handoff-2026-06-11-site-support-perf.md:104-110`.
  - "Blob over a SAB view is rejected, same as ImageData", hence the slice.
    [V] `BibMediaPlayer.cpp:207-209`.
- *Control* is seven fire-and-forget op codes to the page thread
  (`MAIN_THREAD_ASYNC_EM_ASM`): 1 play, 2 pause, 3 seek, 4 volume, 5 muted,
  6 rate, 7 unload. [V] `BibMediaPlayer.cpp:404-411`, `web/browser.html:675-702`.
- *Events* come back as `{id, code, a, b}` through the export
  `bib_media_event`, which re-posts itself to the engine thread before
  touching any player state. Eleven codes: loadedmetadata, canplay,
  canplaythrough, playing, pause, timeupdate, ended, error, durationchange,
  progress, seeked. [V] `BibMediaPlayer.cpp:50-63,530-560`, `web/browser.html:649-660`.
- *Clock.* The host element is the clock. The guest caches `currentTime` only
  when a `timeupdate` event arrives [V] `BibMediaPlayer.cpp:10-17,332-337`.
  The HTML spec fires `timeupdate` every 15 to 250 ms (the comment WebCore
  itself carries at `third_party/WebKit/Source/WebCore/html/HTMLMediaElement.cpp:2214`)
  [V], so the guest's `currentTime` was that coarse [I].
- *Thread.* The element lives on the page (browser main) thread. In the
  ordinary-Worker build the same protocol goes over `postMessage`.
  [V] `BibMediaPlayer.cpp:3-8`, `web/non-pthread-support.js:15-24`.
- *Sync to video.* None. There was no video in this engine.
- *Autoplay.* Left to the host element, with a comment that states the whole
  policy [V] `web/browser.html:681-688`:

  > "Autoplay policy applies to the HOST element; guest clicks land on our
  > canvas, so a user gesture usually exists. A rejection is surfaced as
  > MediaError.code 2 (network) — closest spec fit the engine can map without
  > a play-promise channel."

  So a blocked `play()` reached the guest as a *network error*, not as a
  rejected play promise. The scoping note had asked for "the spec equivalent"
  (`NotAllowedError`) [V] `analysis-media-playback.md:93-96`. A focused
  "autoplay-default" test was listed as a follow-up and no such test exists.
  [V] `handoff-2026-06-11-site-support-perf.md:146-148`; [V] by absence in `tools/`.

**What it could not do,** by construction: streaming, MSE, video, any access to
samples, anything above 64 MiB. Its planned successors were M-B (a host
`<video>` positioned over the canvas, hole-punch) and M-C (mirror
`SourceBuffer.appendBuffer` bytes to a host `MediaSource`).
[V] `analysis-media-playback.md:60-73,108-112`. Neither was built. M-C was
replaced by the opposite decision, below.

### 1.3 Generation 2: WebCodecs PCM into an `AudioContext` (the YouTube path)

The October work put a rule in writing [V] `README.md:5-6,37-38` (of
`docs/research/napi/wasm-media-source-2026-10-01/`):

> "The guest API calls these native objects; it never delegates to the hosting
> browser's MediaSource, ManagedMediaSource, SourceBuffer or URL registry."
>
> "The browser is currently the **codec and PCM output provider**, not the
> MediaSource provider."

The stated reason is a server-side host: one "must supply the private
configure/decode/readiness/drain/present/destroy codec port and PCM sink,
using its own decoders, pixel output and audio output" [V] `README.md:39-43`.
The port plan later made it a gate: "No release depends on the host browser's
DOM or MediaSource implementation." [V] `docs/plans/wasix-webgpu-gui.md:267-268`.

**Path of one AAC packet, pthread build** (each arrow a copy unless noted):

1. `AudioDecoder` output callback, a task on the engine worker, queues the
   `AudioData`. [V] `media-source-runtime.js@cd25903a:146`; today
   `MediaSourceBindings.cpp:299-311`.
2. On the player's tick, every `AudioData` whose timestamp is at most
   **180 ms** ahead of the player clock is taken. One wholly in the past is
   closed unplayed. [V] `MediaSourceBindings.cpp:430,439`.
3. `AudioData.copyTo(pcm, {planeIndex: 0, format: 'f32'})` into a new
   `ArrayBuffer`. [V] `MediaSourceBindings.cpp:440-444`.
4. NAPI copies it into Wasm memory. [V] `MediaSourceBindings.cpp:445`.
5. `malloc` + `memcpy`, then `MAIN_THREAD_ASYNC_EM_ASM`. [V] `BibMediaSource.cpp:412-418`.
6. On the page thread: `HEAPU8.slice` out of the shared heap. [V] `BibMediaSource.cpp:416`.
7. `context.createBuffer(channels, frames, rate)` and a per-sample
   de-interleave loop. [V] `web/media-pcm-sink.js:37-38`.
8. `createBufferSource()`, `connect(gain)`, `start(max(time, currentTime), offset)`.
   [V] `web/media-pcm-sink.js:15-16`.

That is five copies of every packet and one thread hop to the page thread,
which is also the thread that runs the URL bar, input and presentation
[V] `docs/summaries/decision-013-napi-non-pthread-worker.md:5-9`.

**Clock and sync.** The guest is the master. [V] `BibMediaSource.cpp:519-537`:

- `tick()` adds wall-clock delta times rate to `m_time`, clamped to the end of
  the buffered range it is in.
- `audioControl()` sends `{time, playing, rate, volume, muted, audio}` to the
  sink on play, pause, seek, rate, volume, mute, track change and end. It is
  not sent periodically. [V] `BibMediaSource.cpp:319-335,377,383,514,535`.
- The sink anchors `(player.media, player.clock = context.currentTime)` at a
  control message and starts each packet at
  `player.clock + (packet.pts - player.media) / player.rate`.
  [V] `web/media-pcm-sink.js:13,26`.
- It re-anchors only when a control message disagrees with its own
  extrapolation by more than **0.12 s**. [V] `web/media-pcm-sink.js:24-26`.
- Nothing flows back. The guest never learns what was heard, the output
  latency, or whether the context is running. [V] the sink's only outputs are
  a log callback and `diagnostics()`, `web/media-pcm-sink.js:4,30,44`.

Consequences [I], from the code above:

- Video follows `MonotonicTime`; audio follows `AudioContext.currentTime` from
  the last anchor. Two clocks, no drift correction between control messages.
- A guest stall longer than the 180 ms lookahead produces silence: step 2 only
  runs on a tick, and after the stall packets that are wholly in the past are
  closed unplayed.
- A stall of the *guest's buffered range* (the clamp in `tick()`) stops the
  guest clock while already-scheduled audio keeps playing, and no control
  message re-anchors the sink.

The bring-up notes say as much [V] `README.md:79-81`:

> "AV synchronization under prolonged buffering or heavy thread stalls still
> needs timing characterization; these tests verify playback correctness, not
> precise output latency or native performance."

**Bounds.** 180 ms ahead; at most 32 retained packets; at most 64 scheduled
nodes; at most 16,384 frames a packet, 1 to 6 channels, 7,350 to 192,000 Hz.
Past a bound the packet is dropped and `errors` is incremented.
[V] `web/media-pcm-sink.js:35-36,41`, `README.md:76-78`.

**Autoplay.** `context.resume()` is called whenever a control message says
"playing", from a message handler, not from inside a gesture handler. A
rejection is counted and logged; the guest is not told and its clock keeps
running. [V] `web/media-pcm-sink.js:30`. In Chrome this works when the page
already has a user activation, which a click on the canvas gives [I].

**Ordinary-Worker ("nativeenv") build.** Same sink, on the page; the worker
posts `{type: 'mse-pcm', ...packet}` and transfers the buffer.
[V] `web/non-pthread-worker.js:184`, `web/non-pthread-support.js:4,14`.

### 1.4 Was sound ever audible in the tab?

- [V] The M-A test asserts the guest fired `playing` and `ended`, its clock
  passed 0.5 s on a 1 s WAV, and a host element reached `ended`.
  `tools/media-test.mjs:65-87`.
- [V] The YouTube test asserts `scheduled > 0`, `errors === 0` and
  `state === 'running'`. `tools/napi/youtube-playback-test.mjs:28`.
  Recorded: ordinary Worker 281 packets, 277 scheduled; pthread 256 packets,
  224 scheduled; both `running`.
  `docs/research/napi/wasm-media-source-2026-10-01/youtube-playback-{nativeenv,pthread}.json@cd25903a`, key `audio`.
- [V] Every one of those tests launches Chromium headless with
  `--autoplay-policy=no-user-gesture-required`. `tools/media-test.mjs:16-19`,
  `tools/napi/youtube-playback-test.mjs:10`,
  `tools/napi/media-source-integration-test.mjs:108`,
  `tools/napi/media-url-integration-test.mjs:84`.
- [V] The handoff calls M-A "SHIPPED" and the README says the Short "played in
  both NAPI builds". `handoff-2026-06-11-site-support-perf.md:126`, `README.md:109-111`.
- [I] Nothing records a person hearing it, an output-latency figure or an A/V
  offset. The codex review closes on exactly that: "Audio/video
  synchronization during prolonged buffering and precise output latency remain
  future measurements" [V] `codex-review.md:67-68`.

---

## 2. How decoded video reached the screen "without VideoFrame CPU copies"

### 2.1 Before 2026-10-08: through the CPU

The first version copied every frame [V] `README.md:24-25,74-75`:

> "Presentation copies pixels through CPU memory. Direct texture/frame imports
> are a later optimization; this is not a native-speed video claim."

`VideoFrame.copyTo(..., {format: 'RGBA'})` into an `ArrayBuffer`, NAPI into
Wasm, `SkData::MakeWithCopy` into a raster image, then Skia's own upload.
[V] `media-source-runtime.js@cd25903a:183-188`, `BibMediaSource.cpp@cd25903a:244-254`.
The screenshots in the bring-up directory (`nativeenv-video.png`,
`pthread-video.png`, `youtube-playback-nativeenv.png`,
`youtube-playback-pthread.png`, `gpu-demo.png`) are all from this commit, so
they show the CPU-copy path in both threading modes [V] `git show --stat cd25903a`.

### 2.2 From 2026-10-08: one GPU blit, same worker, no transfer

The claim in `docs/plans/wasix-webgpu-gui.md:52-53` is backed by
[V] `docs/research/graphite-webcore-backend-2026-10-08.md:162-165`:

> "Video frames reach WebCore's drawing path with zero `VideoFrame.copyTo()`
> calls in GPU playback. ... Paused-frame device restoration also passes in
> both builds without CPU frame copies."

**The mechanism, step by step.**

1. The provider picks the frame to show (§3.1) and calls `codecFrameGPU`
   with the `VideoFrame` object itself.
   [V] `media-source-runtime.js@fd3102eb` (function `presentCodec`, "Upload the
   physical decoder frame into WebCore's owned GPU texture"); today
   `MediaSourceBindings.cpp:419-423,476`.
2. `importHostTexture(value, /*videoFrame*/ true)` asks for the size
   (`displayWidth`/`displayHeight`) through
   `bib_napi_host_video_frame_info_v1`. [V] `src/napi/bindings/CanvasBindings.cpp:237-250`,
   `src/napi/runtime-provider.js:596-607`.
3. **Graphite (WebGPU) path.** `bib_napi_host_webgpu_texture_v1` runs this in
   the engine's own JS scope [V] `src/napi/runtime-provider.js:563-565`:

   ```js
   const texture = device.createTexture({size:[width,height],format:'rgba8unorm',usage:GPUTextureUsage.COPY_DST|GPUTextureUsage.COPY_SRC|GPUTextureUsage.TEXTURE_BINDING|GPUTextureUsage.RENDER_ATTACHMENT});
   device.queue.copyExternalImageToTexture({source}, {texture,premultipliedAlpha:true,colorSpace:'srgb'}, [width,height]);
   BibNapi.refreshViews(); BibNapi.u32[output >>> 2] = WebGPU.importJsTexture(texture);
   ```

   `device` is `Module.preinitializedWebGPUDevice`, the renderer's own device
   [V] `runtime-provider.js:558`. `WebGPU.importJsTexture` is emdawnwebgpu's
   helper that enters a JS-created `GPUTexture` into the C handle table
   [V] `EM/cache/ports/emdawnwebgpu/emdawnwebgpu_pkg/webgpu/src/library_webgpu.js:198`
   (`makeImportJsObject('Texture')`; the note at `:154-155` says "importing is
   not a "move" into the API, rather just a "copy"").
   Skia then adopts the handle as an image:
   `backend->adoptTexture(wgpu::Texture::Acquire(texture), ...)`
   [V] `CanvasBindings.cpp:251-263`.
4. **Ganesh (WebGL2) path.** `gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, gl.RGBA,
   gl.UNSIGNED_BYTE, frame)` into a GL texture the C side generated, with
   `UNPACK_PREMULTIPLY_ALPHA_WEBGL` on and flip off, then
   `SkImages::BorrowTextureFrom`. [V] `runtime-provider.js:584,608-620`,
   `CanvasBindings.cpp:265-290`.
5. The player stores the image as its current frame; WebCore draws it when it
   paints or composites the video element. [V] `BibMediaSource.cpp:394-408,370`.
6. The provider keeps that one `VideoFrame` open as `currentFrame` and closes
   the previous one, so a paused picture can be imported again after a device
   loss. [V] `MediaSourceBindings.cpp:478-481,501-507`;
   `graphite-webcore-backend-2026-10-08.md:69-71`.
7. Where there is no GPU renderer the import returns null and the provider
   falls back to `copyTo`. [V] `MediaSourceBindings.cpp:485-499`.

**Not used:** `importExternalTexture`, a transferred `VideoFrame`, an
`ImageBitmap` intermediate, `requestVideoFrameCallback` on a host element.
[V] the only `importExternalTexture` in `src/` forwards a *guest page's* own
`navigator.gpu` call, and feeds it an RGBA `VideoFrame` built from a pixel
snapshot: `src/napi/bindings/WebGPUBindings.cpp:614-631,656-663`. The notes
say of that path "This currently copies decoded pixels; it is not zero-copy"
[V] `docs/research/napi/webgpu-2026-10-02/video-url/README.md:29-30`.

### 2.3 Threading mode: both, and the reason it was easy

It passed 54/54 "on both builds" [V] `graphite-webcore-backend-2026-10-08.md:108-109,158-159`.
The two builds are:

- **pthread**: `-sPROXY_TO_PTHREAD`, the whole engine on one dedicated
  pthread (a worker), `-sPTHREAD_POOL_SIZE=4`, canvas transferred to it as an
  `OffscreenCanvas`. [V] `src/embedder/embedder.cmake:174-201`.
- **ordinary Worker ("nativeenv")**: `BIB_PTHREAD=0`, unshared memory, WebCore
  and guest JavaScript together in one dedicated Worker, no COOP/COEP.
  [V] `decision-013-napi-non-pthread-worker.md:5-9,25-27`.

In both, three things share one worker and one JS realm:

| Thing | Where | Source |
|---|---|---|
| `VideoDecoder` / `AudioDecoder` | constructed by the NAPI provider in the engine's realm | [V] `media-source-runtime.js@cd25903a:116-117,146` |
| the renderer's `GPUDevice` | `adapter.requestDevice()` from an `EM_ASYNC_JS` on the engine thread, stored as `Module.preinitializedWebGPUDevice` | [V] `src/graphics/GraphiteWebCore.cpp:20-38,74-79` |
| WebCore and the page's script | the engine thread | [V] `BibMediaPlayer.cpp:3-8` |

And that worker's event loop turns constantly. The engine never blocks: the
host page's `requestAnimationFrame` calls `bib_tick()`, which posts one
collapsed task to the engine thread; the task runs `WTF::RunLoop::cycle()` and
returns. [V] `src/embedder/main.cpp:936-955,701-705` ("processed whenever the
engine pthread returns to its event loop — which the event-driven pump
guarantees").

So WebCodecs output callbacks, `copyTo` promises and the synchronous
`copyExternalImageToTexture` all ran where the frame already was. **Zero
worker hops per frame, no JSPI on the frame path, no ordering problem between
a frame arriving and the copy that names it.** [I] from the three rows above.

### 2.4 What it cost or dropped

- **One GPU blit and one `rgba8unorm` texture per shown frame.** The browser
  does the YUV-to-RGB conversion inside `copyExternalImageToTexture`, to sRGB,
  premultiplied. Skia never sees the planes. [V] `runtime-provider.js:563-564`.
  Textures were created per frame and, later, recycled through a pool of 3
  spares once Skia's last GPU use completed. [V] `src/graphics/GraphiteBackend.cpp:543-544,570-596`.
- **Presentation times are approximate.** `presentationTime` and
  `expectedDisplayTime` are both "now" at upload. [V] `BibMediaSource.cpp:401-402`;
  `video-url/README.md:35-37`.
- **No performance number.** The video-URL checks ran "under Chromium
  153/SwiftShader, not performance benchmarks" [V] `video-url/README.md:62-63`.
  The Graphite report's "1.5–1.8× lower CPU paint/presentation cost" is pages,
  not video [V] `wasix-webgpu-gui.md:65-67`. Whether Chrome kept the frame on
  the GPU inside the copy was never checked [I].
- **Decoders in the page's realm.** The provider had to capture every WebCodecs
  constructor and prototype method before guest script ran, so page code could
  not tamper with them. [V] `media-source-runtime.js@cd25903a:116-134`;
  `graphite-webcore-backend-2026-10-08.md:71-72`.
- **Presentation depends on the engine thread.** A long script task stops
  video. Recorded for the June engine as blocks of "0.1–2s"
  [V] `docs/summaries/handoff-2026-06-13-gpu-present-stutter.md:31-33`.

### 2.5 Why the WASIX build copies RGBA through the CPU

- [V] The two import functions are stubs on WASIX:

  ```cpp
  napi_status bib_napi_host_video_frame_info_v1(napi_env,napi_value,uint32_t*,uint32_t*) { return napi_generic_failure; }
  napi_status bib_napi_host_video_frame_upload_v1(napi_env,napi_value,uint32_t) { return napi_generic_failure; }
  ```

  `tools/wasix/browser-page/RuntimeBridge.cpp:913-914`, under the comment
  "GL uploads and decoded host media are not part of this target" (`:895-896`).
  So `importHostVideoFrame` returns null and the provider takes its `copyTo`
  fallback. [V] `CanvasBindings.cpp:247-249`, `MediaSourceBindings.cpp:476,485-499`.
- [V] The result: `copyTo` RGBA, NAPI into Wasm, `SkData::MakeWithCopy`, GPU
  upload; "About 10% of frames are dropped at 480p60".
  `docs/plans/youtube-playback.md:16-18`.

What was lost in the move [I], each from a [V] fact:

1. **The device stopped being a JS object in the guest's worker.** Under
   Emscripten it was `Module.preinitializedWebGPUDevice`. Under WASIX the
   guest holds integer handles served by wasmer-webgpu's host, and in the tab
   the device has lived in a separate GPU-owner worker since 2026-11-04
   ([V] `tools/wasix/browser-page/engine-worker-factory.js:6-7`).
2. **There is no `importJsTexture`.** emdawnwebgpu lets host JS make a texture
   and hand the guest a handle for it. wasmer-webgpu has only the embedder
   hook `copyExternalImage(handle, image)` into a texture the guest already
   made. [V] `tools/wasix/browser-page/worker-host.js:335-343`.
3. **The one bridge that exists is `ImageBitmap`-only.** The owner rejects
   anything else, closes it after one copy and sizes by `width`/`height`,
   which a `VideoFrame` lacks. [V] `tools/wasix/browser-page/shared-gpu-owner.js:138-145`;
   `youtube-playback.md:153-155`.
4. **The decoder and the device are now in different workers.** The decoders
   are still created in the guest's engine worker
   ([V] `MediaSourceBindings.cpp:241-248`), so a frame must cross to the
   owner. Emscripten never had to solve that.

The WebGL route (`texImage2D`) went away with the GL renderer: on WASIX
`bib_napi_host_bitmap_upload_v1` is also a stub [V] `RuntimeBridge.cpp:911`.

---

## 3. Frame pacing and budgets

### 3.1 What drove presentation

| Layer | Driver | Source |
|---|---|---|
| Engine cadence | The **page thread's** `requestAnimationFrame` calls `bib_tick()`; off-thread it posts one task to the engine pthread and collapses bursts with an atomic flag. | [V] `main.cpp:936-955` |
| Direct-present mode | A no-op `self.requestAnimationFrame` loop in the engine worker, only so the canvas placeholder gets rendering opportunities. | [V] `main.cpp:3616-3627` |
| Media clock | A WebCore `Timer` at **1/60 s** on the engine thread, fired from `RunLoop::cycle()`. `tick()` advances the clock by wall time and calls `presentCodec` for video then audio. | [V] `BibMediaSource.cpp@cd25903a:199,268-287` |
| Frame choice | The latest queued frame with `timestamp <= clock + 1000 µs`. Every earlier one is closed. | [V] `media-source-runtime.js@cd25903a:178-180`; today `MediaSourceBindings.cpp:460-467` |
| `requestVideoFrameCallback` (guest API) | Delivered by WebCore's rendering update after a frame is presented; not used to drive playback. | [V] `video-url/README.md:32-37` |

No display link, no vsync feedback, no `requestVideoFrameCallback` on a host
element, no predicted present time. The display-refresh clock and the 120 Hz
catch-up tick came later, on WASIX. [V] `BibMediaSource.cpp:562-594`.

### 3.2 How many frames were held

| Bound | Value | Effect at the bound | Source |
|---|---|---|---|
| Decoder readiness | `frames.length + decodeQueueSize < 12` (video), `< 24` (audio) | `isReadyForMoreSamples` is false; WebCore stops enqueueing. A later output or present event calls `m_source->resume()`. | [V] `media-source-runtime.js@cd25903a:150`; `MediaSourceBindings.cpp:531`; `BibMediaSource.cpp:384` |
| Frames in flight to the renderer | 1 (`state.copying`) | `present` returns at once | [V] `MediaSourceBindings.cpp:458,475` |
| Shown frame kept open | 1 (`currentFrame`) | closed when replaced or on detach | [V] `MediaSourceBindings.cpp:478-481` |
| Renderer textures | 3 spares, else destroyed | | [V] `GraphiteBackend.cpp:544` |
| Presenter credit (page ← engine `ImageBitmap`s) | `maxInFlight` 1, then 3, then 1 | engine skips the paint; damage stays armed | [V] `web/engine-pre.js:171-177,189-201,315`; `web/browser.html:353-361` |
| Encoded data | 32 MiB parser input, 64 MiB per SourceBuffer, 4096×4096 | append error | [V] `README.md:64-65` |

So one player held at most about 13 open `VideoFrame`s (up to 12 queued, plus
the one shown or in flight) [I]. Chrome never stalled at that level in the
recorded runs (320×240 fixture, 480×854 Short) [V that the runs pass; I that
the decoder's pool was never reached]. The instrumented run counted 4 video
and 2 audio decoders, 108 or 109 `VideoFrame`s and 138 `AudioData`, every one
closed. [V] `README.md:131-134`.

### 3.3 Slow consumers

- **Video.** Late frames are skipped at the next tick by the "latest due"
  rule. Under Emscripten they were closed without being counted
  [V] `media-source-runtime.js@cd25903a:180`. The counter
  (`mediaSourceCodecDropped`) arrived on 2026-10-23 [V] `git log -S`, commit
  b7f8df83; before that "`getVideoPlaybackQuality()` reported 0 frames"
  [V] `youtube-playback.md:66-68`.
- **Decoder.** Backpressure is a predicate the guest polls when the host tells
  it something changed. It never blocks and never calls back into WebCore
  synchronously. [V] `BibMediaSource.cpp:380-386`.
- **Audio.** Three places lose packets silently: wholly-past `AudioData` at the
  guest (`MediaSourceBindings.cpp:439`), a packet whose whole duration has
  passed at the sink (`media-pcm-sink.js:14`), and the 32-packet and 64-node
  caps (`:36,41`). [V]

### 3.4 Reported numbers

- **Dropped video frames under Emscripten: none recorded.** [V] by absence in
  `docs/research/napi/` and the two READMEs.
- **Audio packets not started** [V counts; I cause]: ordinary Worker 281
  received, 277 scheduled; pthread 256 received, 224 scheduled, over about 13 s
  of a Short with one seek and one pause
  (`youtube-playback-{nativeenv,pthread}.json@cd25903a`). Each packet is 1,024
  frames (287,744 / 281). Because a resume schedules retained packets a second
  time (`media-pcm-sink.js:29`), `received - scheduled` is a lower bound: at
  least 4 and at least 32 packets (about 0.09 s and 0.74 s at 44.1 kHz) were
  late or stale when they reached the page. The local two-second fixture lost
  none (110 of 110, both builds) [V] `nativeenv.json`, `pthread.json@cd25903a`.
- **Presenter credit**, June engine, saturated Discord page, same binary
  [V] `handoff-2026-06-13-gpu-present-stutter.md:20-24`:

  | inflight | mean fps | worst stall |
  |---|---|---|
  | 1 | 6.6 | 2150 ms |
  | 3 | 13.8 | 1750 ms |
  | 6 | 15.4 | 1350 ms |

  The next day depth 3 was withdrawn [V] `docs/summaries/handoff-2026-06-14-present-fix-and-jsc-crash.md:133-138`:

  > "rcap=0: inflight=1 → 17-38fps; inflight=3 → 0.1-3fps (near-frozen).
  > Depth-3 floods. Mechanism: early-credit (page acks `{t:"ready"}` BEFORE
  > `transferFromImageBitmap` ...) + depth-3 lets the engine post faster than
  > the page drains → collapse. Depth-1 self-paces."

  And depth 1 had its own defect: the acknowledgement returned the credit but
  did not schedule production, so "the engine idles until the next host rAF
  (~16ms/frame)" [V] `handoff-2026-06-14-present-fix-and-jsc-crash.md:141-146`.
- **Callbacks are not displayed frames.** The pthread build reported 69.8
  animation callbacks a second on a heavy canvas while screenshots showed
  "1/8 (frozen on the first frame)". [V] `docs/research/threading-comparison.md:18,24-37`.
- **Later, on WASIX, for scale:** in-tab about 10% dropped at 480p60 with CPU
  copies; native 197-248 frames dropped in YouTube's first 12 s against
  Chrome's 8, with main-thread stalls of 0.44 to 0.99 s.
  [V] `youtube-playback.md:16-18,269-272`.

---

## 4. Lessons and regrets the notes record

**Threading, `PROXY_TO_PTHREAD` and the main thread**

1. Host media objects live on the page thread, so every C-to-JS hook must be a
   `MAIN_THREAD_*EM_ASM` from day one: "W-B0 proved worker Modules don't
   inherit page hooks". [V] `analysis-media-playback.md:75-81`.
2. Events into the engine must re-post themselves to the engine thread and
   carry only plain values (`{id, code, a, b}`), with the registry lookup after
   the hop. [V] `BibMediaPlayer.cpp:530-560`; commit 74b6a6c3 message.
3. The Emscripten proxy queue is drained only "whenever the engine pthread
   returns to its event loop". [V] `main.cpp:701-705`. A design that parks the
   engine cannot use it.
4. A synchronous proxy to the page thread (for `canPlayType`) is affordable
   only cached. [V] `BibMediaPlayer.cpp:95-108`.
5. One engine thread runs script and raster and media. A heavy frame blocks it
   for 0.1 to 2 s. [V] `handoff-2026-06-13-gpu-present-stutter.md:31-33`. The
   audio design had 180 ms of cushion against that (§1.3).
6. The ordinary-Worker build exists because some hosts cannot send COOP/COEP.
   There the same media protocol runs over `postMessage`.
   [V] commit 14e71802 message; `decision-013-napi-non-pthread-worker.md:25-38`.

**SharedArrayBuffer**

7. A `Blob` (and `ImageData`) cannot be made over a view of shared memory; the
   bytes must be sliced out first. [V] `BibMediaPlayer.cpp:207-209`.
8. Heap views go stale after memory growth; the PCM copy calls
   `growMemViews()` first. [V] `BibMediaSource.cpp:415`; `codex-review.md:52-54`.

**JSPI and Asyncify**

9. No Asyncify anywhere. [V] `CLAUDE.md` (Threads); `wasix-webgpu-gui.md:256`.
10. JSPI cannot suspend under a live author-JavaScript frame, so no
    synchronous pixel API can be built on an async GPU map.
    [V] `graphite-webcore-backend-2026-10-08.md:37-45`.
11. Host callbacks can arrive while the engine is suspended in a checkpoint.
    The device-lost callback "only parks GPU work"; teardown "waits for the
    next serialized engine tick". [V] `graphite-webcore-backend-2026-10-08.md:58-63,67-69`.

**Autoplay**

12. "Autoplay policies apply to the HOST element (user-gesture state lives in
    the guest)". [V] `analysis-media-playback.md:93-96`.
13. There was no channel for a blocked start. M-A mapped it to a network
    error; the PCM sink only logged it. Every test bypassed the policy with a
    browser flag. [V] §1.2, §1.3, §1.4.

**Capability answers**

14. Turning `canPlayType` from "" to truthful makes sites take untested paths,
    so it was flag-gated. [V] `analysis-media-playback.md:85-90`.
15. YouTube decides before it constructs anything: with AAC missing it
    "rejected the audio codec before constructing MediaSource and displayed
    'Your browser can't play this video.'" [V] `README.md:111-113`.

**WebCodecs behaviour**

16. After a `flush()` the next chunk must be a key frame. [V] `README.md:71-72`.
17. There is no decode-only flag. The provider keeps a set of timestamps and
    closes those frames on output, which is keyed on the timestamp alone.
    [V] `MediaSourceBindings.cpp:256,307,539`.
18. `VideoFrame.copyTo` is a promise that cannot be cancelled; the provider
    allows one in flight and "suppresses late copies" after a decoder is
    destroyed. [V] `README.md:35`; `MediaSourceBindings.cpp:395-416`.
19. Any decoder error ends the decoder; the player then destroys both codecs
    and reports a decode error. [V] `BibMediaSource.cpp@cd25903a:239`.
20. One global decoder description cannot serve buffered samples of two
    formats: "Supporting buffered old/new formats requires per-sample format
    association". [V] `README.md:68-70`. Fixed later with a reconfigure at the
    first sync sample of the new format [V] `youtube-playback.md:146-149`.
21. Reordered AVC streams start after time zero, which stalled start-up.
    [V] `codex-review.md:21-22`; `BibMediaSource.cpp:522-529`.
22. Frames and audio data leak unless every path closes them; the tests count
    constructions against closes. [V] `README.md:131-134`.
23. Review found, in the first version: size-change callbacks on every frame,
    a timer running while paused, no drain at end of stream, a seek reported
    complete too early, and host APIs visible in guest Workers.
    [V] `codex-review.md:21-25`.

**Device loss**

24. A paused picture must survive a device replacement, so the shown frame is
    kept open and "Stale sources cannot be imported into the replacement
    device". [V] `graphite-webcore-backend-2026-10-08.md:69-71,84-87`.

**Networking**

25. A host media element given a URL fetches outside the guest's network
    stack and cookies. Only bytes the guest fetched may reach it.
    [V] `analysis-media-playback.md:44-58`; `handoff-2026-06-11-site-support-perf.md:104-110`.

**WebCore**

26. A `Page` without an identifier has no media session manager and every
    `play()` parks forever: "pending promise, paused stays true, no error".
    [V] commit 74b6a6c3 message; `handoff-2026-06-11-site-support-perf.md:136-141`.

**Overlay presentation (planned, never built)**

27. A host `<video>` over the canvas has "z-order (guest popups render UNDER
    the overlay), CSS transforms/clips ignored, fullscreen needs
    special-casing". [V] `analysis-media-playback.md:61-67`.

**YouTube**

28. Shorts chose separate `video/mp4; codecs="avc1.4d401e"` and
    `audio/mp4; codecs="mp4a.40.2"` buffers at 480×854.
    [V] `youtube-playback-pthread.json@cd25903a`.
29. It also needed a `Window` prototype fix (commit cd25903a message) and,
    later, the hosting browser's User-Agent; and it stops serving after about
    60 s for attestation. [V] `youtube-playback.md:19-25,56-59`.

**Measurement**

30. Callback rate is not displayed frame rate (§3.4).
31. A light page hides pacing bugs: "The first light-isolator A/B was the
    WRONG test; the saturated A/B proved the win."
    [V] `handoff-2026-06-13-gpu-present-stutter.md:27-30`.
32. No media performance, latency or sync figure was ever taken on
    Emscripten. [V] `README.md:74-75,79-81`; `codex-review.md:67-68`.

---

## 5. What wasmer-media re-uses, what it drops

### 5.1 Re-used

| Emscripten-era mechanism | In the design |
|---|---|
| Browser WebCodecs as the codec, WebCore's MSE and demuxers in the guest | §0, §1, §10 "Stays" |
| Readiness bound on queue plus held outputs (12 / 24) | `maxPendingChunks`, `maxOpenFrames`, `WouldBlock` (§4) |
| Guest picks the latest due frame on its own tick | §6.4 |
| `copyExternalImageToTexture` of a `VideoFrame` into a renderer texture | §6.1 "Copy" form |
| Timestamps set for decode-only | `DecodeOnly` flag; "a browser host drops the frame itself" (§4) |
| Reconfigure in order at a key frame | `configSerial` (§4) |
| PCM pushed toward a page-side `AudioContext` | §7, §9.2 "page half" |
| Host's truthful capability answer, cached, synchronous to WebCore | `GetSupport` (§4) |
| Shown frame kept for device loss | frames "outlive the decoder", `Export` names a target (§2, §9.2) |

### 5.2 Dropped

| Dropped | Replaced by |
|---|---|
| Host `Audio()` element mirror | nothing in tier 1; the tier-2 renderer is its descendant |
| `AudioBufferSourceNode` scheduling from the page thread | AudioWorklet draining a SharedArrayBuffer ring |
| Guest wall clock as master, sink as slave, no feedback | `GetPosition` (frames heard, host time, latency) |
| Blocked start invisible to the guest | `Blocked` stream state |
| Decoders in the guest's own worker and realm | host-owned media worker |
| Frame, device and copy in one worker | frame posted to the device's worker |
| `importJsTexture` (host makes the texture, guest gets a handle) | guest makes the texture, host copies into it by id |
| `texImage2D` of a `VideoFrame` | none (no GL renderer on WASIX) |
| `VideoFrame.copyTo` RGBA as a normal path | `CopyTo` as the fallback only |
| Media tick from a 60 Hz timer fed by page rAF | `WindowRedrawRequested` |

### 5.3 Was a dropped mechanism better?

**A host-page media element for audio.** Better at four things, worse at the
ones tier 1 needs.

- *Better:* it keeps playing with every guest thread busy; it copies nothing;
  it does pitch-preserving `playbackRate` (the design's decision 9 leaves that
  to a guest library); the browser applies device latency and autoplay rules
  itself. [I] from §1.2.
- *Worse or impossible:* it has no sample input. To play what WebCore's MSE
  holds, the host element would need a host `MediaSource` fed re-muxed
  container bytes, which is what the design calls tier 2 ("a real `<video>`
  with `MediaSource` fed re-muxed fMP4", §8) and what the project ruled out in
  writing for the engine itself (`wasix-webgpu-gui.md:267-268`). Its clock
  reached the guest at `timeupdate` cadence. It cannot serve a guest that
  generates PCM (the SDL3 and FFmpeg ports of milestone M1), and a native host
  has no equivalent short of `AVPlayer`. [V] for each fact, §1.2; [I] for the
  comparison.
- *Verdict:* not better for the job §7 defines. Its one decisive advantage,
  sound that survives a stalled guest, is the same thing gate 3's "host-side
  link from an audio decoder to an output" would buy, without giving up PCM.

**`importExternalTexture` for frames.** Not applicable: it was never the
renderer's path (§2.2). The Emscripten bindings do carry the pieces
(`importJsExternalTexture` and a `WGPUExternalTextureBindingEntry` handler,
[V] `EM/cache/ports/emdawnwebgpu/emdawnwebgpu_pkg/webgpu/src/library_webgpu.js:187,1431`),
but Nauta did not use them, and Skia Graphite had no way to sample one [I].
The design's "External texture | reserved | later" loses nothing Nauta had.

**The mechanism that *was* better: no worker hop.** Under Emscripten the copy
was a same-thread synchronous call on a frame that was already there. The
design's hypothesis adds, per shown frame, a `postMessage` transfer from the
media worker to the device's worker, plus in Nauta a blocking round trip
through the GPU owner's queue (such waits "measured about 7 ms a frame on an
ordinary page", design §6.1), plus an ordering problem the design names itself
("Nothing yet orders a frame's arrival at the owner before the copy that names
it"). The Emscripten topology is gate 2's second arm, "decoders inside the GPU
owner": there, too, the decoder and the device share a worker that runs no
guest and whose loop turns. Nauta's history is functional evidence for that
arm (54/54 in two builds) and none for the hop. [V] §2.3; [I] the mapping.

---

## What this confirms in the wasmer-media design

1. **Push audio with a position clock is the right replacement.** The
   push-without-feedback sink lost packets under load (at least 32 of 256 in
   the pthread YouTube run), had two undisciplined clocks and 180 ms of stall
   tolerance, and its authors flagged sync as unmeasured. §1.3, §3.4.
2. **`Blocked` must be a stream state.** Emscripten Nauta had no channel for
   it and reported a blocked start as a network error or not at all; every
   test hid the policy behind a browser flag. §1.2, §1.3, §1.4.
3. **The copy form works.** `copyExternalImageToTexture` of a decoded
   `VideoFrame` into the renderer's own texture ran in two builds with zero
   `copyTo` calls. §2.2.
4. **A stated frame budget and bounded input are needed and sufficient.**
   A bound of 12 on queue-plus-held and explicit close on every path kept
   Chrome's decoder running; the tests had to count closes to prove it. §3.2.
5. **Guest-side frame choice works.** "Latest due, close the rest" on the
   guest's tick is what shipped. §3.1.
6. **`DecodeOnly`, a per-chunk cookie, ordered reconfigure with a serial, and
   non-fatal failure** each answer a defect the Emscripten provider worked
   around (lessons 17, 19, 20).
7. **`CopyTo` as an asynchronous fallback that never writes guest memory
   late** matches the one-in-flight, late-copy-suppressed provider (lesson 18).
8. **Capability answers are load-bearing** and must not exceed what the guest
   can demux (lessons 14, 15).
9. **No callbacks into the guest.** Every Emscripten media event already
   crossed as a small record re-posted to the engine thread (lesson 2).
10. **The page half belongs on the page thread** and must be shipped as a
    script the embedder loads; that is what `media-pcm-sink.js` was.
11. **The tier split.** The overlay's recorded defects (lesson 27) are the
    ones §8 lists for the layer target; the host-element audio path is tier 2
    in miniature (§5.3).
12. **The tab does not survive a busy guest thread without more work**
    (§14 risk 4): the same was true and recorded under Emscripten (lesson 5).

## What this contradicts or weakens

1. **Design §9.2:** "WebCodecs callbacks are event-loop tasks, so they cannot
   run in a worker that is blocked. The decoders therefore live in a worker
   that runs no guest". The premise holds; the conclusion is one of two.
   Nauta's only working GPU frame path had the decoder *in the device's
   worker* (§2.3). The design lists that as an arm of gate 2 but frames it as
   the fallback ("If it fails: decoders move into the device's worker") and
   argues against it in advance ("Putting decoders inside it would put
   WebCodecs output tasks on that same loop"). The repository holds evidence
   for the same-worker topology and none for the hop. **Weakened [I]:** the
   two arms should enter gate 2 as equals.
2. **Design §10, copies per shown frame:** "Tab (Chrome) | 3 CPU copies of
   RGBA | 0 CPU, 1 GPU blit [I until gate 2]". The "0 `copyTo`, 1 blit" half
   is already [V] for a same-worker copy on Chrome 154 with Metal
   (`graphite-webcore-backend-2026-10-08.md:130-131,162-163`). What stays [I]
   is narrower than the sentence says: the worker hop, and whether Chrome
   keeps the frame on the GPU inside the copy. **Weakened as too pessimistic
   in one half and silent on the other.**
3. **Design §1, rejected table:** "A pull audio callback | CoreAudio and
   AudioWorklet pull on real-time threads a Wasm guest cannot run on". As a
   statement about Wasm this is false in the toolchain Nauta was built with:
   Emscripten's Wasm Audio Worklets call an exported Wasm function from the
   worklet's `process()` ([V] `EM/src/audio_worklet.js:36`,
   `this.callback = {{{ makeDynCall('iipipipp', 'opts.callback') }}}`; the
   callback type is `EmscriptenWorkletNodeProcessCallback`,
   `EM/system/include/emscripten/webaudio.h:139`). Nauta never used it
   (`ENABLE_WEB_AUDIO` off), so its history neither supports nor refutes the
   rejection. **Weakened [V]:** the reason should read "a WASIX guest under
   our hosts", and the sibling reports on Emscripten's worklets decide whether
   the rejection itself stands. (The Wasmer JS SDK tree has no mention of
   AudioWorklet: [V] by absence, `grep -rIl -i audioworklet third_party/wasmer-sdk-upstream`.)
4. **Design §10 and decision 13:** "The Emscripten build that `CLAUDE.md`
   describes has the NAPI WebCodecs provider as its only codec path". It has a
   second media path that uses no WebCodecs: `BibMediaPlayer`, the host
   `Audio()` mirror, still compiled into the Emscripten embedder
   ([V] `src/embedder/embedder.cmake:42`). **Contradicted [V], minor:** if the
   provider were deleted, that build would still play `<audio src>` under
   `?media=1`.
5. **Design §7:** "The page half resumes the context inside every activation
   event (keydown, mousedown, pointerup, touchend)." Not contradicted, but the
   Emscripten sink shows a simpler arrangement ran: `resume()` from a message
   handler, relying on the activation a canvas click had already given the
   page (§1.3). It was never tested without the autoplay flag. **Neither
   confirmed nor weakened; untested in both forms [I].**
6. **Design §12 M3 exit, "at most 0.5% dropped frames".** The repository has
   no dropped-frame figure for the one configuration that had a GPU frame
   path in a tab, and the in-tab 10% figure is for the CPU-copy path. The
   baseline the design asks for cannot be taken from history. **Weakened as
   under-evidenced [V by absence].**

## What the design should adopt

1. **Make "decoders in the device's worker" a first-class topology in gate 2
   and in §9.2,** described as the configuration Nauta already ran, with the
   Emscripten numbers (54/54, two builds, zero `copyTo`). Decide 10c on
   measurement with no stated favourite.
2. **Give the browser copy form a host-made-texture variant, or say why not.**
   Emscripten's `importJsTexture` let the host create the texture at the
   frame's size and hand back a handle, so the guest never stated a size or
   format and the host could pool (3 spares). The design's copy form makes the
   guest create the destination. A `wgpuWasix...ImportExternalImageCopy` that
   returns a pooled handle would also sidestep the 8-bit generation problem
   §6.2 raises for per-frame handles.
3. **Count the shown frame in the budget, explicitly.** One `VideoFrame` per
   player stayed open indefinitely while paused so it could be re-imported
   after device loss. `maxOpenFrames` should state that a held "current" frame
   counts, and gate 7 should run with one frame pinned.
4. **Credit windows: ack must wake the producer, and depth above 1 needs a
   reason.** Nauta's presenter went 1 → 3 → 1 and found both failure modes
   (§3.4). For the GPU-pinned-frames cap and for `DecoderWritable`: the
   release of a slot must itself schedule production (the design's "arrives
   with no further call" does this; keep it and test it), and gate 2 should
   record the result at pinned-frame caps of 1, 2 and 3 under a saturated
   page, not a light one.
5. **Measure displayed frames, not callbacks,** in every gate that says
   "missed refreshes" (lesson 30), and take baselines on a saturated page
   (lesson 31).
6. **Write the audio lookahead and the loss counters into the ABI.** The
   Emscripten sink's three silent drop sites (§3.3) are the argument for
   `GetPosition` reporting underrun frames, and for `AudioOutputWritable`
   carrying free frames. Size the default ring against the measured stalls,
   not against 180 ms.
7. **Keep the "bytes only, never URLs" rule for any host media element** in
   tier 2 (lesson 25), and state it in §8.
8. **Report a blocked start as `NotAllowedError`-equivalent to the guest,**
   never as a network or decode error (lesson 13), and add an M0 test that
   runs *without* `--autoplay-policy=no-user-gesture-required`.
9. **Document the same-realm hazard as a reason for the media worker.** In
   both Nauta builds the decoders shared a realm with page script and the
   provider had to capture intrinsics first (§2.4). A media worker removes
   that, which is a stronger argument for it than the blocked-loop one.
10. **Record presentation timestamps honestly.** The Emscripten path set
    presentation and expected-display time to "now at upload". The design's
    request for a predicted present time in the redraw record (§6.4) is what
    fixes it; `requestVideoFrameCallback` metadata is the consumer.
11. **Reword the pull rejection** to scope it to WASIX guests on these hosts
    (contradiction 3).
12. **Reword decision 13** to name both Emscripten media paths
    (contradiction 4).

## Open questions

1. Did anyone hear the Emscripten build's sound in a headed tab, and was the
   A/V offset ever looked at? Nothing in the repository says.
2. In the same-worker topology, did Chrome keep the `VideoFrame` on the GPU
   through `copyExternalImageToTexture`, on each platform? It was asserted
   only as "no `copyTo`".
3. How many open `VideoFrame`s does Chrome's hardware decoder tolerate before
   it stops producing? Nauta held about 13 and never met the limit, at small
   sizes only. (Gate 7.)
4. With decoders inside the GPU owner, how much do WebCodecs output tasks
   delay the guest's blocking GPU round trips, and the reverse? This is the
   design's objection to the topology and it has no number.
5. Does `AudioContext.resume()` from a message handler succeed in Chrome,
   Safari and Firefox once the page has had one activation, or must it be
   inside the handler? The Emscripten sink assumed the former and was only
   run with the policy disabled.
6. What were the 32 unscheduled PCM packets in the pthread YouTube run: late
   because the page thread was busy, or stale after the seek? The evidence
   file cannot tell them apart.
7. Is a host-made, pooled destination texture acceptable to wasmer-webgpu's
   strict handle model, or must the guest always create the destination?
8. If the Emscripten build is kept (decision 13), does it keep its
   `AudioBufferSourceNode` sink, or does the worklet page half get an
   Emscripten entry point too?
9. Would the audio-only host-element path be worth keeping as a tier-2
   "audio renderer" for long progressive files (podcasts, music) in the tab,
   where it costs no guest CPU and survives any stall? It needs only bytes
   the guest already fetched, but today a whole-file download and a 64 MiB
   cap.
