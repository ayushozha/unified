# Emscripten and video frames: main loop, frame pacing, canvases in workers, external textures

Date: 2026-11-11. Research only: nothing was built, run or changed.

**Question.** The wasmer-media design (`docs/plans/wasmer-media.md`, "the
design") gives a guest opaque frame handles, a host-stated budget of open
frames, bounded decoder input, and lets the guest pick a frame at each redraw.
Emscripten is the most mature Wasm-in-browser toolchain. What does it do for
frame pacing, canvases in workers, getting browser video frames into GL or
WebGPU textures, and naming JS objects from C, and does that confirm or
overturn the design?

**Tags.** [V] = read in the cited source or official document. [I] = inferred.

**Path keys.**

| Key | Meaning |
|---|---|
| `EM/` | `third_party/emsdk/upstream/emscripten/` (Emscripten 6.0.0, `EM/emscripten-version.txt`) |
| `DAWN/` | `third_party/webgpu-dawn/third_party/dawn/src/` (emdawnwebgpu lives in it) |
| `SDK/` | `third_party/wasmer-sdk-upstream/` |
| `EMDOC/` | `https://raw.githubusercontent.com/emscripten-core/emscripten/main/site/source/docs/` (the docs are not in the release checkout; line numbers are of the raw file fetched 2026-11-11) |
| `SDL/` | `https://raw.githubusercontent.com/libsdl-org/SDL/main/` |
| `GSTW/` | `https://raw.githubusercontent.com/fluendo/gst.wasm/main/gst.wasm/subprojects/gst-plugins-web/` (main at `b689bf8c`, 2026-10-07) |
| `QTMM/` | `https://raw.githubusercontent.com/qt/qtmultimedia/dev/src/plugins/multimedia/wasm/common/` (dev, fetched 2026-11-11) |
| `CR/` | `https://raw.githubusercontent.com/chromium/chromium/main/` (main at `f0b3ea5e`, 2026-11-11) |

A sibling report, `emscripten/nauta-emscripten.md`, covers what Nauta's own
Emscripten build did for media in depth. This report cites that code only
where it answers one of the six questions.

---

## 0. In one page

1. **Emscripten has no video API at all.** A search of `EM/src`,
   `EM/system/include` and `EM/system/lib` for `VideoDecoder`, `VideoFrame`,
   `WebCodecs` and `requestVideoFrameCallback` finds zero files [V]. Its
   `glTexImage2D` takes only heap pixels (`EM/src/lib/libwebgl.js:1701-1715`)
   [V]. Every program that shows browser video writes its own `EM_JS`.
2. **Pacing is "return to the event loop and be called at the next
   `requestAnimationFrame`".** There is no frame budget, no deadline, no
   predicted present time and no refresh-rate query anywhere in Emscripten
   [V, §1]. A slow frame is simply late; nothing queues up and nothing is
   caught up. A hidden tab gets no callbacks.
3. **A blocked worker cannot present.** `OffscreenCanvas.commit()` was removed
   from browsers, so `emscripten_webgl_commit_frame()` is a no-op for an
   OffscreenCanvas context (`EM/src/lib/libhtml5_webgl.js:297-300`) [V], and
   Dawn's bindings abort in `wgpuSurfacePresent` [V, §1.5]. A frame reaches
   the screen only when the worker that owns the canvas lets its event loop
   turn. This is the same fact the design's §6.1 builds on.
4. **JS objects are named by small integers in per-thread tables, with no
   generation.** Emval reuses freed slots last-in-first-out and asserts on use
   from another thread; Dawn's bindings key a table on the C++ object's
   address and leave the `VideoFrame` behind an imported external texture for
   the program to close by hand, in the official test through a `window`
   global [V, §3]. The design's wide-generation handle table, explicit close
   and closure-held id map each fix a weakness that is visible here.
5. **Every port that decodes with the browser keeps the decoder in a thread
   whose event loop is free, and blocks or polls from the others.** gst.wasm
   runs a "runner" pthread on `emscripten_set_main_loop` and has streaming
   threads wait on a condition variable; Qt stays on the main thread in a
   rAF callback; Nauta's Emscripten build polled a readiness predicate [V,
   §4]. None calls back into blocked code. That confirms the design's
   topology and its rejection of callbacks.
6. **The numbers in the wild are small.** Nauta's Emscripten provider: at most
   12 video or 24 audio items, frames held plus `decodeQueueSize` together.
   gst.wasm: 32 chunks in the browser's queue, no bound on frames. Qt: one
   frame per rAF, closed in the same call. Chromium's own "saturation" for
   the VideoToolbox decoder is 4 concurrent decodes [V, §5].
7. **Three things the design should change or add** (§6, and the closing
   sections): account for frames still in flight when the budget is reached;
   say that predicted present time and refresh interval are estimates in a
   browser; and name the reserved external-texture form with the types
   `webgpu.h` already has, because Dawn's Emscripten bindings already import
   a `VideoFrame`-backed `GPUExternalTexture` from C.

---

## 1. How an Emscripten program paces frames

### 1.1 The main loop is one rAF callback per iteration

- `emscripten_set_main_loop(func, fps, simulate_infinite_loop)` registers one
  function per thread. With `fps <= 0` it selects `EM_TIMING_RAF` with value
  1; with `fps > 0` it selects `EM_TIMING_SETTIMEOUT` with `1000/fps` ms. [V]
  `EM/src/lib/libeventloop.js:495-501`
- With `simulate_infinite_loop` it then throws `'unwind'`, which is how a C
  `main` that "never returns" hands its thread back to the browser. [V]
  `EM/src/lib/libeventloop.js:506-508`
- The runner calls the user function once and then asks the scheduler for the
  next call. There is never more than one pending request, so callbacks cannot
  pile up behind a slow frame. [V] `EM/src/lib/libeventloop.js:487-492`
- **The main-loop function receives no timestamp.** The runner ignores the
  argument rAF passes and calls a `void(void)` (or `void(void*)`) function.
  [V] `EM/src/lib/libeventloop.js:440-441,487`, `:394-396`, `:512-514`
- The lower-level `emscripten_request_animation_frame(cb, userData)` and
  `emscripten_request_animation_frame_loop` do pass rAF's timestamp, as a
  `double`: [V] `EM/src/lib/libhtml5.js:2376-2388`

  ```js
  emscripten_request_animation_frame: (cb, userData) =>
    requestAnimationFrame((timeStamp) => {{{ makeDynCall('idp', 'cb') }}}(timeStamp, userData)),
  ```

  The docs describe that value as "the current high precision timer value
  (value of `performance.now()`) at the time of the call" [V]
  `EMDOC/api_reference/html5.h.rst:2443-2444`. That is loose: rAF's argument is
  one timestamp per frame, shared by every callback of the frame, and it marks
  the start of the frame, not when the frame will be shown. MDN: "the end time
  of the previous frame's rendering", and "each receives the same timestamp
  even though time has passed". [V]
  `https://developer.mozilla.org/en-US/docs/Web/API/DedicatedWorkerGlobalScope/requestAnimationFrame`
- The docs now recommend `emscripten_request_animation_frame_loop` as the
  standard way to write a main loop. [V]
  `EMDOC/porting/emscripten-runtime-environment.rst:56-62`

### 1.2 Timing mode and swap interval

`emscripten_set_main_loop_timing(mode, value)` [V]
`EM/src/lib/libeventloop.js:320-391`, `EM/system/include/emscripten/emscripten.h:50-54`:

| Mode | What schedules the next tick | `value` |
|---|---|---|
| `EM_TIMING_RAF` (1) | `requestAnimationFrame` | "swap interval": run the callback on every `value`-th rAF |
| `EM_TIMING_SETTIMEOUT` (0) | `setTimeout(runner, max(0, tickStart + value - now))` | milliseconds between tick starts |
| `EM_TIMING_SETIMMEDIATE` (2) | `scheduler.postTask`, else a `postMessage` emulation | unused |

- The swap interval is a counter of callbacks, not a measure of time: [V]
  `EM/src/lib/libeventloop.js:472-477`

  ```js
  // Implement very basic swap interval control
  MainLoop.currentFrameNumber = MainLoop.currentFrameNumber + 1 | 0;
  if (MainLoop.timingMode == EM_TIMING_RAF && MainLoop.timingValue > 1 && MainLoop.currentFrameNumber % MainLoop.timingValue != 0) {
    // Not the scheduled time to render this frame - skip.
  ```

- `eglSwapInterval`, `glfwSwapInterval`, SDL1's `SDL_GL_SetSwapInterval` and
  SDL3's `Emscripten_GLES_SetSwapInterval` are all thin calls to that
  function: interval 0 becomes `EM_TIMING_SETTIMEOUT, 0`, interval n becomes
  `EM_TIMING_RAF, n`. [V] `EM/src/lib/libegl.js:576-586`,
  `EM/src/lib/libglfw.js:1541-1545`, `EM/src/lib/libsdl.js:3415`,
  `SDL/src/video/emscripten/SDL_emscriptenopengles.c:47-61`
- The docs: rAF is "**HIGHLY** recommended if you are doing rendering", and
  "Using the JavaScript `setTimeout` function is known to cause stutter and
  generally worse experience". [V] `EMDOC/api_reference/emscripten.h.rst:415-419,590`
- SDL3 says the same of its own callback rate hint: "browser timers are
  super-unreliable in modern times, so you likely won't hit your desired
  callback rate with good precision." [V]
  `SDL/src/main/emscripten/SDL_sysmain_callbacks.c:35-39`
- **No refresh-rate query exists.** `GLFW_REFRESH_RATE` is reported as 0. [V]
  `EM/src/lib/libglfw.js:139`. A search of `libhtml5.js`, `libeventloop.js`,
  `libbrowser.js` and `html5.h` for "refresh" and "vsync" finds nothing. [V]
  The docs only say what a swap interval of n "means" on a 60 Hz or 120 Hz
  display. [V] `EMDOC/api_reference/emscripten.h.rst:568-576`

### 1.3 What happens when a frame is late, and when the tab is hidden

- **Late frame under rAF:** the next rAF is requested only after the callback
  returns (§1.1), so the browser's own rule applies: the callback runs at the
  next frame it can, missed refreshes are lost, and the program is told
  nothing. Emscripten keeps no count of missed frames. [V for the code path;
  I for "told nothing", from the absence of any such field]
- **Late frame under `setTimeout`:** the delay is clamped to zero, so the loop
  runs back to back until it is on time again; it does not run extra
  iterations to catch up. [V] `EM/src/lib/libeventloop.js:336-339`
- **The fake rAF** (used only where `globalThis.requestAnimationFrame` is
  missing) assumes 60 Hz and drops the slots it missed: [V]
  `EM/src/lib/libeventloop.js:290-310`

  ```js
  while (now + 2 >= MainLoop.nextRAF) { // fudge a little, to avoid timer jitter causing us to do lots of delay:0
    MainLoop.nextRAF += 1000/60;
  }
  ```

- **Main loop blockers** (`emscripten_push_main_loop_blocker`) replace frames:
  while the queue is not empty the runner executes one blocker per
  `setTimeout(0)` and renders nothing. [V] `EM/src/lib/libeventloop.js:442-467`
- A `preMainLoop` hook that returns `false` skips one frame. [V]
  `EM/src/lib/libeventloop.js:272-278`
- **Hidden tab:** "browsers will typically stop calling
  `requestAnimationFrame` callbacks, but `setTimeout`-based main loop will
  continue to be run, although with heavily throttled intervals." [V]
  `EMDOC/api_reference/emscripten.h.rst:592`. Emscripten's main loop does not
  react to visibility itself. A program asks for the event:
  `emscripten_set_visibilitychange_callback` fills `{hidden, visibilityState}`
  and is proxied to the registering thread. [V]
  `EM/src/lib/libhtml5.js:1728-1779`
- Because rAF stops, SDL1's audio refill is "over-called" from both rAF and
  timers, and keeps 5 buffers queued "so that we won't starve that easily if
  a frame takes long to complete". [V] `EM/src/lib/libsdl.js:2436-2447`.
  That is audio pacing tied to the render loop, which is the failure the
  design's push ring avoids.

**Answer to "is there any notion of a frame budget, deadline or predicted
present time?"** No. The whole model is: be called once per refresh, get a
frame-start timestamp if you used the html5 call, get nothing if you used the
main loop. [V]

### 1.4 In a pthread

- A main loop can be set in a pthread; the thread must have returned from its
  entry function so its worker's event loop is free: "running a synchronously
  blocking main loop is not compatible with the emscripten_set_main_loop()
  function." [V] `EMDOC/api_reference/emscripten.h.rst:437-443`
- The docs still say "`requestAnimationFrame()` API is not available in web
  workers ... the effect of syncing up to the display's refresh rate is
  emulated, and generally will not precisely line up with vsync intervals."
  [V] `EMDOC/api_reference/emscripten.h.rst:445-448`. That is stale. The code
  uses the real one wherever it exists
  (`EM/src/lib/libeventloop.js:304-310`), `emscripten_request_animation_frame`
  has no `__proxy` annotation and so runs on the calling thread
  (`EM/src/lib/libhtml5.js:2376`), and the HTML Standard gives
  `DedicatedWorkerGlobalScope` the same `AnimationFrameProvider` mixin as
  `Window` [V] `https://html.spec.whatwg.org/multipage/imagebitmap-and-animations.html`.
  MDN lists it as available across browsers since March 2023 and requires the
  worker to descend from a window. [V] MDN URL above. Nauta's own Emscripten
  embedder used a worker rAF loop for direct present
  (`src/embedder/main.cpp:3616-3626`) and the SDK's WebGPU test notes
  "`requestAnimationFrame` in workers at 60 Hz" on Chrome 154
  (`SDK/packages/webgpu/tests/browser/README.md:57-62`). [V]
- **Time origins differ per thread.** "do not compare absolute time values
  returned by performance.now() across threads ... In a Web Worker/pthread,
  this function returns the number of milliseconds since the Worker hosting
  that pthread started up." [V] `EMDOC/api_reference/html5.h.rst:2533-2538`.
  A rAF timestamp taken on the page is therefore not on a worker's clock.

### 1.5 Canvases in workers: three modes, and who presents

| Mode | Link flags | Where the GL context lives | How a frame is presented |
|---|---|---|---|
| Transferred OffscreenCanvas | `-sOFFSCREENCANVAS_SUPPORT` | in the pthread; "pinned" to it | implicitly, when the pthread's event-loop task ends |
| Proxied context | `-sOFFSCREEN_FRAMEBUFFER`, `proxyContextToMainThread = EMSCRIPTEN_WEBGL_CONTEXT_PROXY_ALWAYS` (or `_FALLBACK`) | on the main thread; the pthread renders into an offscreen FBO | `emscripten_webgl_commit_frame()` blits the FBO on the main thread |
| Main thread only | none | main thread | implicitly at the end of the callback |

- The canvas is transferred at `pthread_create`:
  `emscripten_pthread_attr_settransferredcanvases(&attr, "#canvas")`, or for
  `-sPROXY_TO_PTHREAD` the link-time list `OFFSCREENCANVASES_TO_PTHREAD`
  (default `"#canvas"`). The main thread calls
  `canvas.transferControlToOffscreen()` and puts the result in the transfer
  list of the thread's start message. [V] `EM/src/lib/libpthread.js:798-897`,
  `EM/src/settings.js:1758-1766`, `EM/system/include/emscripten/threading.h:88`
- A transferred canvas belongs to one pthread: "only the pthread that created
  the context can enable access to it ... OffscreenCanvas-based contexts are
  essentially 'pinned' to the pthread that created them." [V]
  `EMDOC/api_reference/html5.h.rst:2169`
- A proxied context "will have a performance and latency impact": "all WebGL
  API calls will be proxied as asynchronous messages from the pthread into
  the main thread". [V] `EMDOC/api_reference/html5.h.rst:2171`. In the C glue,
  calls with no result are posted without waiting
  (`ASYNC_GL_FUNCTION_n` → `emscripten_async_run_in_main_runtime_thread`),
  calls that return a value or read a pointer wait
  (`VOID_SYNC_GL_FUNCTION_n` → `emscripten_sync_run_in_main_runtime_thread`),
  and `glTexImage2D` copies the pixels and posts. [V]
  `EM/system/lib/gl/webgl_internal.h:25,61`, `EM/system/lib/gl/webgl1.c:296-313`.
  This is the same shape as Nauta's GPU-owner worker, with the main thread as
  the owner.
- **Explicit swap does nothing on an OffscreenCanvas.** [V]
  `EM/src/lib/libhtml5_webgl.js:297-300`:

  ```js
  // We would do GL.currentContext.GLctx.commit(); here, but the current implementation
  // in browsers has removed it - swap is implicit, so this function is a no-op for now
  // (until/unless the spec changes).
  ```

  So Emscripten's own test of a blocking render loop in a pthread
  (`glClear; emscripten_webgl_commit_frame();` then a 16 ms busy-wait,
  `EM/test/browser/gl_in_pthread.c:40-57`) can only show frames through the
  proxied mode. [V for the code; I for the consequence]
- **What paces a render loop in a worker:** the worker's own rAF if it
  returned to its event loop (§1.4); otherwise nothing. A blocking loop paces
  itself with `usleep(16*1000)` and must pump proxied calls by hand:
  `emscripten_current_thread_process_queued_calls()`. [V]
  `EM/test/browser/test_webgl_resize_offscreencanvas_from_main_thread.c:13-52`
- **WebGPU:** `wgpuInstanceCreateSurface` takes
  `WGPUEmscriptenSurfaceSourceCanvasHTMLSelector`, resolves it with
  `findCanvasEventTarget` (which finds a transferred OffscreenCanvas in a
  pthread) and calls `getContext('webgpu')`. Only `Fifo` is accepted as a
  present mode. [V] `DAWN/third_party/emdawnwebgpu/pkg/webgpu/src/library_webgpu.js:2017-2034,2593-2595`.
  Presenting is refused outright: [V] `library_webgpu.js:2668-2671`

  ```js
  wgpuSurfacePresent: (surfacePtr) => {
    // TODO: This could probably be emulated with ASYNCIFY.
    abort('wgpuSurfacePresent is unsupported (use requestAnimationFrame via html5.h instead)');
  },
  ```

  wasmer-webgpu's JS host is the emulation that comment imagines: its present
  suspends the guest with JSPI until the next rAF, and falls back to a
  macrotask "A page that is not visible has no frames". [V]
  `SDK/packages/webgpu/js/webgpu_host.js:796-807`

### 1.6 Making blocking code yield: Asyncify and JSPI

- Asyncify rewrites the program so `emscripten_sleep()` can unwind to the
  event loop; overhead is "usually not extreme, something like 50% or so".
  JSPI uses the engine; "The code size will remain the same." [V]
  `EMDOC/porting/asyncify.rst:17-24,489-491`
- Neither is tied to the display. `emscripten_sleep(ms)` is
  `new Promise((resolve) => setTimeout(resolve, ms))`. [V]
  `EM/src/lib/libasync.js:480-481`. SDL3's `SDL_GL_SwapWindow` under Asyncify
  is `emscripten_sleep(0)` ("give back control to browser for screen
  refresh"), so a ported blocking loop presents at timer cadence, not at
  vsync. [V] `SDL/src/video/emscripten/SDL_emscriptenopengles.c:147-154`
- The docs say nothing about frame pacing under either mechanism beyond "this
  rewriting causes size and speed overhead while
  `emscripten_request_animation_frame_loop / emscripten_set_main_loop` ... do
  not". [V] `EMDOC/porting/emscripten-runtime-environment.rst:110-114`
- While a sleep is pending the main loop is paused and resumed around it. [V]
  `EM/src/lib/libasync.js:371-373,419-421`. And "It is *not* safe to start an
  async operation while another is already running." [V]
  `EMDOC/porting/asyncify.rst:552-553`
- **A background thread does not need either to wait for async work.** A JS
  library function marked `__proxy: 'sync'` and `__async: 'auto'` runs on the
  main thread and "The calling thread will block until the async operation on
  the main thread is completed ... background threads can block on proxied
  work even without ASYNCIFY enabled." [V] `EMDOC/porting/pthreads.rst:61-69`.
  The C form is `emscripten_proxy_sync_with_ctx` + `emscripten_proxy_finish`:
  the caller blocks until another thread, at any later time, marks the task
  finished. [V] `EM/system/include/emscripten/proxying.h:49-50,69-75`
- A worker receives proxied work through `Atomics.waitAsync` on its mailbox,
  that is, only when its event loop is free. [V]
  `EM/src/lib/libpthread.js:1293-1327`

---

## 2. How browser video frames get into a GL or WebGPU texture

There is no Emscripten function for it. The pattern is always the same three
steps: get the JS texture object from the binding's table, call the browser's
own upload with a DOM or WebCodecs source, close the source.

### 2.1 WebGL

GL names index per-context JS tables, so an `EM_JS` body can reach the
`WebGLTexture`: `GL.textures[id]`, `GL.currentContext.GLctx`. [V]
`EM/src/lib/libwebgl.js:343-359,372-386`

Qt Multimedia for WebAssembly (main thread, hidden `<video>`): [V]
`QTMM/qwasmvideoframegrabber.cpp:33-46`

```cpp
EM_JS(void, em_texImage2DFromVideo, (const char *videoId, int *widthOut, int *heightOut), {
    ...
    var gl = GL.currentContext.GLctx;
    var video = document.getElementById(UTF8ToString(videoId));
    if (!video) { return; }
    var frame;
    try { frame = new VideoFrame(video); } catch(e) { return; }
    HEAP32[widthOut / 4] = frame.displayWidth;
    HEAP32[heightOut / 4] = frame.displayHeight;
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, frame);
    frame.close();
});
```

Nauta's Emscripten build (engine pthread, WebCodecs `VideoFrame`): [V]
`src/napi/runtime-provider.js:570-585,608-619`

```js
gl.bindTexture(gl.TEXTURE_2D,GL.textures[texture]);
...
gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA8,gl.RGBA,gl.UNSIGNED_BYTE,BibNapi.values[bitmap]);
```

### 2.2 WebGPU (emdawnwebgpu)

Dawn's bindings give JS "import" functions, generated for every object type:
[V] `DAWN/third_party/emdawnwebgpu/pkg/webgpu/src/library_webgpu.js:86-94,164-199`

```js
importJs${object}: (obj, parentPtr = 0) => {
  var ptr = _emwgpuCreate${object}(parentPtr);
  WebGPU.Internals.jsObjects[ptr] = obj;
  return ptr;
},
```

`importJsTexture`, `importJsTextureView`, `importJsDevice` and
`importJsExternalTexture` exist; `WebGPU.getJsObject(ptr)` goes the other way
(`library_webgpu.js:156-163`). [V]

What the bindings do **not** have: any C function for
`GPUQueue.copyExternalImageToTexture` or `GPUDevice.importExternalTexture`.
Both appear only in the Closure externs file
(`.../webgpu-externs.js:268,575`). [V] A C program therefore does the browser
call in `EM_JS` and imports the result.

- **External texture, no copy.** The bindings do carry the consuming side:
  a bind group entry may chain `WGPUExternalTextureBindingEntry`, and a layout
  entry `WGPUExternalTextureBindingLayout`. [V]
  `library_webgpu.js:1460-1482,1590-1591`. Dawn's own test builds a
  `VideoFrame`, imports it, and samples it as `texture_external` from C++: [V]
  `DAWN/src/emdawnwebgpu/tests/SpotTests.cpp:391-410,430`

  ```cpp
  window.myVideoFrame = new VideoFrame(cvs, {timestamp : 0});
  const jsExternalTexture = device.importExternalTexture({source : window.myVideoFrame});
  const cExternalTexture = WebGPU.importJsExternalTexture(jsExternalTexture);
  return cExternalTexture;
  ```

- **Copy form.** Nauta's Emscripten build: [V]
  `src/napi/runtime-provider.js:563-565`

  ```js
  const texture = device.createTexture({size:[width,height],format:'rgba8unorm',usage:...});
  device.queue.copyExternalImageToTexture({source}, {texture,premultipliedAlpha:true,colorSpace:'srgb'}, [width,height]);
  BibNapi.refreshViews(); BibNapi.u32[output >>> 2] = WebGPU.importJsTexture(texture);
  ```

  wasmer-webgpu's JS host has the same call as an embedder-only helper,
  `copyExternalImage(handle, source, options)`. [V]
  `SDK/packages/webgpu/js/webgpu_host.js:3171-3207`

### 2.3 From a pthread

- An `HTMLVideoElement` does not exist in a worker, so a `<video>` source is
  main-thread only. Nauta's first Emscripten media engine crossed to the main
  thread with `MAIN_THREAD_ASYNC_EM_ASM` because "host elements must live
  there". [V] `src/embedder/BibMediaPlayer.cpp:3-8`. SDL3 states the general
  rule for its port: "Rendering _must_ be done on the main thread ... a hard
  requirement on the web." [V] `SDL/docs/README-emscripten.md:118-121`
- A WebCodecs `VideoFrame` does exist in a worker and is Transferable, so
  everything in §2.1 and §2.2 works in the pthread that owns the GL or WebGPU
  context. Nauta's Emscripten build did exactly that in its engine thread
  (`src/napi/runtime-provider.js:553-567`). [V]
- **The object is local to the worker that received it.** gst.wasm: "Note
  that VideoFrames are only available for the thread that created it and is
  not shared among any other JS thread, as each thread has it's own local
  variables." [V] `GSTW/gst-libs/gst/web/gstwebvideoframe.cpp:24-27`
- **Emscripten pthreads have no direct channel to each other.** gst.wasm's
  transfer helper posts the object from the worker to the main thread, whose
  handler re-posts it to `PThread.pthreads[tid]`, both with a transfer list.
  [V] `GSTW/gst-libs/gst/web/gstwebtransferable.cpp:64-102`. That is two hops
  and a dependency on the page's main thread for every frame, which is why
  gst.wasm instead runs the decoder on the runner thread of the canvas it
  will draw to (`gst_web_canvas_get_runner (self->canvas)`,
  `GSTW/gst/web/codecs/gstwebcodecsvideodecoder.cpp:206,440`). [V for the
  code; I for the motive, which its disabled comment at `:460-470` supports]

---

## 3. How JS objects are held and named from C

| Table | Key | Reuse | Thread scope | Release | What goes wrong |
|---|---|---|---|---|---|
| Emval (`emscripten::val`, `EM_VAL`) | small even integer; 0-9 reserved | LIFO free list, **no generation** | per thread; asserted | refcount: `_emval_incref` / `_emval_decref` | a stale handle silently names a newer object |
| WebGL names (`GL.textures`, ...) | `GL.counter++` | never | per context, so per thread | `glDelete*` nulls the slot | table only grows |
| emdawnwebgpu `WebGPU.Internals.jsObjects` | address of the C++ object | when malloc reuses the address | per thread's JS | `emwgpuDelete(ptr)` at the last C `Release` | the source behind an imported object is not tracked |
| Nauta NAPI values | `napi_ref` | by the provider | one realm | `napi_delete_reference` plus explicit `close()` | see `nauta-emscripten.md` |

- **Emval.** `emval_handles` is an array of (value, refcount) pairs and
  `emval_freelist` a stack: [V] `EM/src/lib/libemval.js:12-25,63-77`

  ```js
  const handle = emval_freelist.pop() || emval_handles.length;
  emval_handles[handle] = value;
  emval_handles[handle + 1] = 1;
  ```

  Release pushes the slot back at refcount zero (`:87-108`). The only
  detected misuse is handle 0: "Cannot use deleted val" (`:53-55`). A count of
  live handles exists for leak tests: `count_emval_handles` (`:31-34`). [V]
- **Emval is thread-affine.** `val` records its creating thread and asserts
  on every access: `assert(pthread_equal(thread, pthread_self()) && "val
  accessed from wrong thread")`. Moving a `val` to another thread is allowed
  only because "an error will only arise if you access or free it from the
  wrong thread later." [V] `EM/system/include/emscripten/val.h:363-367,389-391`
- **Ownership is by convention.** `val::take_ownership(EM_VAL)` adopts a
  handle made in JS with `Emval.toHandle(...)`; `release_ownership()` gives it
  up; `as_handle()` lends it. [V] `EM/system/include/emscripten/val.h:338,389,397`.
  Qt's frame grabber uses exactly that to wrap `new VideoFrame(video)`. [V]
  `QTMM/qwasmvideoframegrabber.cpp:102-109`
- **Dropping the handle does not close the frame.** A `val` going out of
  scope decrements a refcount; the `VideoFrame` is then garbage, not closed.
  Qt closes in three places for one frame: the success path, the error path,
  and "the output may be gone by then". [V]
  `QTMM/qwasmvideoframegrabber.cpp:129-139,173,180`. gst.wasm closes from its
  allocator's `free`, as a synchronous message to the runner thread, marked
  "FIXME can be async". [V] `GSTW/gst-libs/gst/web/gstwebvideoframe.cpp:110-117,277-284`
- **emdawnwebgpu.** One table for every type, "keyed on the pointer address"
  (`library_webgpu.js:117-123`). C objects are reference counted
  (`webgpu.cpp:166-190`) and the JS entry is deleted after the C++ object:
  "emwgpuDelete() removes the pointer from the jsObjects mapping"
  (`webgpu.cpp:284-293`, `library_webgpu.js:699-702`). Imports are documented
  as copies: "imported objects are not cleaned up as objects created natively
  via the APIs because importing is not a 'move' into the API, rather just a
  'copy'." [V] `library_webgpu.js:153-155`
- **The frame behind an external texture is the program's problem.** Dawn's
  test parks it on a global and closes it by hand: "VideoFrames should always
  be closed manually. `window.myVideoFrame.close(); delete
  window.myVideoFrame;`" [V] `DAWN/src/emdawnwebgpu/tests/SpotTests.cpp:403,467-470`
- **Futures are the one place with a real id.** A `WGPUFuture` is a 64-bit
  `FutureID` from a counter; `wgpuInstanceProcessEvents` completes ready
  `AllowProcessEvents` events in id order and never blocks
  (`webgpu.cpp:508-545`); `wgpuInstanceWaitAny` with a timeout needs Asyncify
  or JSPI and is otherwise unimplemented:
  `abort('TODO: Implement asyncify-free WaitAny for timeout=0')`. [V]
  `webgpu.cpp:547-581,1641-1660`, `library_webgpu.js:712-742`

None of these tables has what the design specifies: a generation, validity on
every thread, or an unguessable name. [V for each table; I for the summary]

---

## 4. WebCodecs from C: what exists

**No official binding.** Emscripten ships none (§0). On the project's mailing
list a maintainer answers a user wiring `VideoDecoder` by hand that "Lambdas
don't currently work with val" and suggests a bound class with `output(val)`
and `error(val)` methods. [V]
`https://groups.google.com/g/emscripten-discuss/c/FA1lvDRk7AQ`

| Project | Decoder | Where it runs | How blocking C meets async output | Frame lifetime | Backpressure |
|---|---|---|---|---|---|
| **gst.wasm** (GStreamer) | `VideoDecoder` through `emscripten::val` | a "runner" pthread per canvas | runner's loop is `emscripten_set_main_loop_arg(..., 0, 1)`; streaming threads send it messages and wait on a `GCond` | `GstMemory` wrapping the `val`; `close()` on free, on the runner | blocks the producer while its counter >= 32 |
| **Qt Multimedia** | hidden `<video>` (or `MediaStream`) | main thread | none needed: a rAF callback plus promise callbacks | one frame per rAF, closed at once | none; the element does it |
| **Nauta, Emscripten build** | `VideoDecoder` / `AudioDecoder` through NAPI | engine worker | WebCore polls `codecReady`; reactions need JSPI checkpoints (decision-008) | `napi_ref` deque, explicit close | frames + `decodeQueueSize` < 12 (video), 24 (audio) |
| **libav.js + bridge** | WebCodecs, in JS | a Worker | not C at all: promise-returning JS | JS | JS |
| **ffmpeg.wasm** | FFmpeg in Wasm | a Worker | message queue; a transcoder | n/a | n/a |
| **Unity Web** | the browser's player | page | n/a | n/a | n/a |
| **Godot Web** | Theora in Wasm, CPU | engine | n/a | n/a | n/a |
| **SDL2 / SDL3** | none | | | | |

- **gst.wasm** is the closest prior art to wasmer-media, and it is recent.
  - The decoder is created with JS closures that call exported C functions:
    `options["output"] = (data) => { Module.gst_web_codecs_video_decoder_on_output (self, data); }`,
    and a `dequeue` listener. [V]
    `GSTW/gst/web/codecs/gstwebcodecsvideodecoder.cpp:343-376`
  - Those callbacks can run because the runner thread's GLib loop is not a
    C loop. The project's GLib fork turns `g_main_loop_run` into
    `emscripten_set_main_loop_arg (g_main_context_emscripten_iterate, loop, 0, 1);`
    [V] `https://raw.githubusercontent.com/fluendo/glib/gst.wasm/glib/gmain.c:4429-4447,4508-4510`.
    `fps = 0` means that loop iterates at rAF cadence (§1.1), so every message
    to the runner waits up to one refresh, and none are served while rAF is
    stopped. [I]
  - Other threads talk to it with `gst_web_runner_send_message` (blocks on
    `g_cond_wait` until the runner has run the callback) or
    `..._send_message_async`. [V] `GSTW/gst-libs/gst/web/gstwebrunner.c:130-177`
  - Output wraps the frame without copying it:
    `memory = gst_web_video_frame_wrap (video_frame, runner);` and pushes it
    downstream. [V] `gstwebcodecsvideodecoder.cpp:202-212`
  - The software path reads back with
    `video_frame.call<val> ("copyTo", data_view, options).await ();`, which
    needs Asyncify or JSPI. [V] `GSTW/gst-libs/gst/web/gstwebvideoframe.cpp:159`
  - The sink draws with a 2D context: `drawImage(video_frame, ...)`, one
    synchronous message to the runner per frame. [V]
    `GSTW/gst/web/gstwebcanvassink.cpp:162-175,222-250`. There is no GL or
    WebGPU import of a frame; the GL branch in the decoder is `#if 0` with a
    note that "transferring the image to a GLTexture requires that both, the
    GL thread and the ..." runner cooperate. [V]
    `gstwebcodecsvideodecoder.cpp:460-470`
  - Flush is not implemented (`/* TODO Call flush */`, `:509`) and the error
    callback is `/* TODO handle this */` (`:231`). [V]
- **Qt Multimedia** lets the browser's media element decode and keep A/V
  sync, and samples it. Each rAF: `new VideoFrame(video)`, upload or
  `copyTo`, `close()`. The rAF timestamp is discarded (`Q_UNUSED(frameTime)`).
  [V] `QTMM/qwasmvideoframegrabber.cpp:225-281`. Its published limits: "all
  operations are on the CPU" in the 2D path, and no codec selection. [V]
  `https://doc.qt.io/qt-6.10/qtmultimedia-wasm.html`
- **Unity:** "Web doesn't support frame accuracy." It keeps its own clock and
  "corrects drift between video playback and Unity time by temporarily
  speeding the playback controls to up or down", disabled on Safari. [V]
  `https://docs.unity.com/en-us/engine/6000.5/manual/platform-specific/webgl/develop/video`
- **Godot:** "The only supported format in core is Ogg Theora"; "Video
  decoding is performed on the CPU"; for mobile or web "it's recommended to
  encode in 720p at most". [V]
  `https://docs.godotengine.org/en/stable/tutorials/animation/playing_videos.html`
- **libavjs-webcodecs-bridge:** "it's common to demux with libav.js then
  decode with WebCodecs". It converts types in JS; there is no C surface. [V]
  `https://raw.githubusercontent.com/Yahweasel/libavjs-webcodecs-bridge/master/README.md:4-10`

The shape that repeats: **the decoder sits on an event loop that never
blocks, and C code that wants to block does so on a lock or a poll in another
thread.** Nobody calls back into blocked Wasm. Nobody uses Asyncify for the
decode path itself; it appears only for read-back (`copyTo`). [I from the
rows above]

---

## 5. "Frame budgets" in the second sense

| Source | What is bounded | Number | Reaction of a full bound | Citation |
|---|---|---|---|---|
| Emscripten runtime | nothing | | | §1-§3 [V] |
| emdawnwebgpu | nothing (no cap on `jsObjects`) | | | `library_webgpu.js:117-123` [V] |
| Nauta, Emscripten build | open frames **plus** `decodeQueueSize`, one counter | 12 video, 24 audio | `codecReady` answers false; WebCore's `SourceBufferPrivate` stops enqueueing | `src/napi/bindings/MediaSourceBindings.cpp:523-531`; `docs/research/napi/wasm-media-source-2026-10-01/README.md:20-22` [V] |
| Nauta, Emscripten build | parser input; native sample store; frame size | 32 MiB; 64 MiB; 4096x4096 | `QuotaExceededError`; eviction | `README.md:64-65` (same file); `MediaSourceBindings.cpp:231` [V] |
| gst.wasm | chunks in the browser's decode queue | 32 (`GST_WEB_CODECS_VIDEO_DECODER_MAX_DEQUEUE`) | producer thread blocks in `g_cond_wait` until a `dequeue` event | `gstwebcodecsvideodecoder.cpp:56,419-429` [V] |
| gst.wasm | decoded frames held | none in the decoder | downstream queues and the sink's clock wait | `:202-216` [V]; [I] |
| Qt Multimedia | frames held | 1, for one function call | n/a | `qwasmvideoframegrabber.cpp:41-45` [V] |
| Chromium, VideoToolbox decoder | concurrent decode requests ("saturation") | 4 | later `decode()` calls stay queued and count in `decodeQueueSize` | `CR/media/gpu/mac/video_toolbox_video_decoder.cc:106-110`; `CR/third_party/blink/renderer/modules/webcodecs/decoder_template.cc:417-420` [V] |
| Chromium media pipeline | "Total number of video frames which are populating in the pipeline" | `kMaxVideoFrames = 4` | | `CR/media/base/limits.h:26-27` [V] |
| Chromium WebCodecs | chunk-metadata entries kept for reordering | 16 | older unmatched entries evicted | `CR/third_party/blink/renderer/modules/webcodecs/video_decoder.cc:720-729` [V] |

Observations:

- **Nobody bounds GPU memory.** Every bound is a count. [V for the rows]
- **gst.wasm's counter is racy.** It increments locally on submit and is
  overwritten with the browser's `decodeQueueSize` at each `dequeue` event
  (`:241-247`, `:428`). Since `decodeQueueSize` falls when a chunk is handed
  to the codec, not when its frame appears, chunks inside the codec are
  counted by neither. [V for the code; I for the consequence, with the rule
  from `webcodecs.md §1.4`]
- **Nauta's single counter avoided that** by adding the frames it held to the
  queue size. It still did not count frames the codec had accepted and not
  yet output. [V] `MediaSourceBindings.cpp:531`
- **A slow consumer is handled by not asking for more**, in all three ports.
  None drops decoded frames in the decoder; dropping is the renderer's
  choice (Qt simply samples the latest; Nauta drops "frames of
  non-displaying samples" on output, `MediaSourceBindings.cpp:245`). [V]

---

## 6. Lessons for the design

### 6.1 Section 4: frame budget and backpressure

1. **Budget the frames in flight.** The design stops feeding at
   `maxOpenFrames` and defines `pendingChunks` as "accepted, not yet handed
   to the backend". Between those two counters sit chunks the browser's codec
   has taken and not yet answered: up to 4 at a time on Chrome's VideoToolbox
   path, plus the stream's reorder depth (§5). Their frames arrive after the
   host has stopped feeding. Either the host stops at
   `open + inFlight >= maxOpenFrames`, with `inFlight = handed to decode() -
   outputs - drops`, or `maxOpenFrames` is stated as a soft limit that can be
   exceeded by a stated margin. [I]
2. **Keep the browser's own queue shallow.** WebCodecs' queue is unbounded
   and only reports (`webcodecs.md §1.4`). A host that forwards every
   accepted chunk straight to `decode()` moves the design's bounded queue
   into an unbounded one it must then `reset()` on a seek. Hold chunks in the
   host's ring and feed the browser up to a small depth. Prior art for the
   depth: 4 (Chromium's own saturation), 12 (Nauta, frames included), 32
   (gst.wasm). [I]
3. **First values.** Nothing here contradicts a `maxOpenFrames` in the range
   8 to 16 and a `maxPendingChunks` of the same order for the browser host.
   12 combined played 30 fps fixtures and YouTube Shorts in Nauta's own
   build. Gate 7 still has to find where Chrome really stops. [I]
4. **`DecoderStalled` is the right invention.** Every port above discovers a
   full pipeline only by polling a number; gst.wasm leaves a thread parked in
   `g_cond_wait` with no way to tell "codec busy" from "consumer holds
   frames". [V §4, §5; I for the judgement]
5. **Count open frames where the guest can see them.** Emscripten ships
   `count_emval_handles` for exactly this kind of leak, and Nauta's provider
   was verified by counting frames created against frames closed. The design
   already puts "pending chunks, open frames" in the `Writable`/`Stalled`
   mailbox records; keep that, and make the headless host fail a test that
   ends with a nonzero count. [I]

### 6.2 Section 6.4: pacing

1. **"The guest picks a frame at each redraw" is what everyone does.** Qt
   samples one frame per rAF; Emscripten's loop is one callback per rAF with
   no queueing; Nauta's `bib_tick` collapses bursts into one pending tick
   (`src/embedder/main.cpp:944-954`). No prior art has the host pick. [V]
2. **Redraws must come from a real rAF, never a timer.** Emscripten's docs
   and SDL3 both say timers stutter (§1.2), and the 60 Hz fake rAF "will not
   precisely line up with vsync" (§1.4). [V]
3. **A redraw record must coalesce.** Emscripten never has two main-loop
   callbacks pending (§1.1). A `WindowRedrawRequested` that queued once per
   refresh behind a stalled guest would deliver a burst of stale redraws.
   [I]
4. **No browser API gives a canvas its present time.** rAF's argument is the
   frame's start time, the same for every callback of the frame (§1.1). The
   only "expected display time" on the web platform belongs to `<video>`:
   `requestVideoFrameCallback`'s `expectedDisplayTime`, "The time at which
   the user agent expects the frame to be visible", next to
   `presentationTime`, "The time at which the user agent submitted the frame
   for composition". [V] `https://wicg.github.io/video-rvfc/`. So in a browser
   the host can only offer rAF time plus a guess of one or two measured
   intervals. [I]
5. **No browser or Emscripten API gives the refresh interval either**
   (`GLFW_REFRESH_RATE` is 0, §1.2). It has to be measured from successive
   rAF timestamps and is unknown for the first frames. [V for the absence;
   I for the remedy]
6. **rAF timestamps are on the clock of the thread that got them** (§1.4).
   wasmer-gui's page script answers redraws from the page's rAF
   (`output-sync.md §1.4`), so the timestamp must be rebased
   (`performance.timeOrigin + t`) before it is compared with a frame
   timestamp or an audio `hostTime` taken in a worker. [V for the rule; I
   for the application]
7. **Hidden means no redraws at all.** rAF stops (§1.3); the decoder then
   stalls on its budget by design. The design should say that this is the
   expected state of a hidden tab, that audio continues, and what the guest
   does on return (drop to the frame matching the audio position). Unity's
   answer to drift, changing playback speed, is the alternative the design
   implicitly rejects. [I]
8. **The presenting worker must turn its event loop once per frame.**
   `commit()` is gone and Dawn aborts on `wgpuSurfacePresent` (§1.5). With a
   guest-owned device this is wasmer-webgpu's JSPI wait for rAF; with Nauta's
   GPU owner it is the owner's free loop. Either way "no media call waits for
   vsync" holds only because the WebGPU side already does. [V for the
   mechanisms; I for the link]

### 6.3 Section 6.1: frame naming and lifetime

1. **Generations are not optional.** Emval's LIFO reuse with no generation is
   the exact hazard the design's wide generation removes (§3). [V]
2. **Cross-thread validity is new ground.** Every handle table in the
   Emscripten world is per thread, and gst.wasm's design is bent around that
   (§2.3). The design's "valid on every guest thread" works only because its
   table is in shared memory and the `VideoFrame` never leaves the host's
   workers. It should say that every operation on a frame from any thread is
   a message to the worker that holds the object, and that `Close` is
   asynchronous there (gst.wasm pays a blocking round trip per close). [I]
3. **Close is separate from release, and must be total.** Qt needs three
   close sites for one frame because `copyTo` is a promise (§3). The design's
   rule that an instance's destruction closes everything, and that `CopyTo`
   never completes into guest memory later, removes that class of leak. [V
   for Qt; I for the judgement]
4. **Never park the frame on a global.** Dawn's own test does
   (`window.myVideoFrame`). The design's closure-held id map is the fix. [V]
5. **Use a direct port between the media worker and the device's worker.**
   The Emscripten route between two pthreads is through the page's main
   thread (§2.3), which would put every frame behind page jank. [V for
   gst.wasm; I for the application]
6. **The external-texture form already has C types.** `webgpu.h` defines
   `WGPUExternalTexture`, `WGPUExternalTextureBindingEntry` and
   `WGPUExternalTextureBindingLayout`, and Dawn's bindings accept an imported
   one made from a `VideoFrame` (§2.2). The design's reserved third form can
   be specified now as one import that returns a `WGPUExternalTexture` for an
   external image id, with the lifetime rule the planes form already has. [V
   for the types; I for the proposal]
7. **Consider an ordered, non-blocking copy.** Emscripten's proxied GL posts
   every call that has no result and blocks only for calls that return
   something (§1.5). The design's copy into the GPU owner is a blocking round
   trip measured at about 7 ms a frame. Queued as an ordered command ahead of
   the draw that uses the texture, with failure reported as a record, it
   would cost the guest nothing per frame. [I]

---

## What this confirms in the wasmer-media design

- **Rejecting callbacks into the guest** (§1 of the design). Emscripten
  delivers work to a pthread only through `Atomics.waitAsync` when its event
  loop is free; a blocking loop must pump by hand; nobody calls into blocked
  Wasm. [V] `EM/src/lib/libpthread.js:1293-1327`,
  `EM/test/browser/test_webgl_resize_offscreencanvas_from_main_thread.c:46-50`
- **Decoders in a worker that runs no blocking guest code, records through
  shared memory** (§9.2). gst.wasm's runner thread and Emscripten's
  `__proxy: 'sync'` + `__async` ("background threads can block on proxied
  work even without ASYNCIFY") are the same topology, and neither needs
  Asyncify or JSPI for decode. [V] `EMDOC/porting/pthreads.rst:61-69`
- **"A frame reaches the screen only when the owner's event loop turns"**
  (§6.1). `commit()` is a no-op; Dawn aborts on present. [V]
- **The copy form is real and synchronous** (§6.1):
  `copyExternalImageToTexture({source: VideoFrame})` then
  `WebGPU.importJsTexture`, in a worker, shipped in Nauta's own Emscripten
  build. [V] `src/napi/runtime-provider.js:563-565`
- **Explicit close and a stated budget** (§4). Every port closes by hand;
  the only ones with any budget chose small counts (12, 32). [V §5]
- **The guest picks the frame at redraw; no media call waits for vsync**
  (§6.4). Same as Qt and as Emscripten's main-loop model. [V]
- **An id-to-`VideoFrame` map in a closure, never on `globalThis`** (§6.2).
  Dawn's test shows the alternative. [V]
- **A worker-to-worker port for frames** (§6.2, "a port from the media
  worker"). The Emscripten alternative relays through the main thread. [V]
- **Truthful capability answers and a guest fallback decoder** are how Godot
  (Theora on CPU, 720p advised) and Qt (no codec selection) end up without
  them. [I]

## What this contradicts or weakens

1. Design §6.4: "For that, wasmer-gui should add a predicted present time and
   the refresh interval to its redraw record (16 more bytes, behind a
   feature; `output-sync §5`)."
   **Weakened.** In a browser neither exists as an API for a canvas. rAF
   gives the frame's start time; only `<video>` has an expected display time;
   the refresh interval is not exposed and Emscripten reports 0. Both fields
   would be host estimates on the browser host, unknown for the first frames,
   and on the page's clock unless rebased. [V for each absence; I for the
   conclusion]
2. Design §4: "At the budget the host stops feeding its backend and queues
   `DecoderStalled`" and §5: "outputs are bounded by the frame budget (an
   unread record counts as open)".
   **Weakened.** Chunks already inside the browser's codec (4 concurrent on
   Chrome's VideoToolbox path, plus reorder depth) still produce frames after
   the host stops feeding, and `decodeQueueSize` does not count them. The
   bound holds only if the host reserves room for them. [I from V constants]
3. Design §6.1, table row: "External texture | reserved | later |
   `texture_external` in WGSL", and "Browsers never expose planes, so this
   form is native only."
   **Weakened as to "later".** Dawn's Emscripten bindings already import a
   `VideoFrame`-backed `GPUExternalTexture` and bind it from C, with an
   official test. The browser's zero-copy form is available today and its C
   types are in `webgpu.h`. [V]
4. Design §9.2: "media worker (host-owned, runs no guest) ... every
   VideoDecoder / AudioDecoder and its frames".
   **Weakened as a default, not refuted.** The one comparable port that had
   to choose (gst.wasm) put the decoder on the thread that owns the canvas,
   because the frame is local to its worker and each hop costs a message.
   That is the alternative topology gate 2 already lists. [V for gst.wasm; I
   for the weight]
5. Design §6.2: "a copy command with a real result" and §6.1 "the guest
   blocks in `Atomics.wait` for a round trip through the owner's command
   queue".
   **Questioned.** Emscripten's proxied GL shows that an ordered command
   without a synchronous result is enough for uploads; a blocking result per
   frame is a choice, not a need. [I]

Nothing found contradicts the push-ring audio design or the rejection of a
pull callback; this report did not study audio.

## What the design should adopt

1. **In-flight accounting for the frame budget**: stop feeding at
   `open + inFlight >= maxOpenFrames`, or publish the overshoot margin in
   `DecoderConfigured`. Add "frames delivered after the last accepted chunk"
   to gate 7. (§6.1 item 1)
2. **A shallow feed depth into the browser's decoder**, separate from
   `maxPendingChunks`, starting at 4 to 8. (§6.1 item 2)
3. **`Estimated` semantics for present time and refresh interval** on the
   browser host: present time = rAF time + k measured intervals, interval 0
   until measured, both rebased to the guest clock. Borrow rVFC's two names
   and definitions (`expectedDisplayTime`, `presentationTime`) so the fields
   mean what web developers already expect. (§6.2 items 4-6)
4. **A coalescing (mailbox) redraw record** and a stated rule that a hidden
   surface gets none. (§6.2 items 3, 7)
5. **Specify the external-texture form now, by feature**: one wasmer-webgpu
   import from an external image id to a `WGPUExternalTexture`, consumed
   through the existing `WGPUExternalTextureBindingEntry`. Build it when a
   guest wants it; do not leave its shape for later. (§6.3 item 6)
6. **Make the per-frame copy an ordered command with an owed error record**
   instead of a blocking call, and measure both in gate 2. (§6.3 item 7)
7. **Write down that frame operations are messages to the holding worker**
   and that `Close` does not wait. (§6.3 item 2)
8. **A leak check in the headless host and the property test**: open frames
   and external images must be zero at instance destruction, as Emscripten's
   `count_emval_handles` is used. (§6.1 item 5)
9. **Do not pump the media worker from rAF.** gst.wasm's runner iterates its
   command loop at rAF cadence, which quantises every decode submission to a
   refresh and stops it when hidden. The media worker should run on message
   and `Atomics.waitAsync` wake-ups only. (§4)

## Open questions

1. How many frames does Chrome deliver after the host stops calling
   `decode()`, per codec and per platform decoder? The constant 4 was read
   for VideoToolbox only; `MojoVideoDecoder` takes its value from the GPU
   process at initialisation (`CR/media/mojo/clients/mojo_video_decoder.cc:218-225,353-356`).
2. Does a `GPUExternalTexture` made from a `VideoFrame` that crossed a worker
   boundary still avoid a copy, and for how long is it valid in a worker that
   keeps running without returning to its event loop? Dawn's test is single
   thread and same task.
3. Does a worker's `requestAnimationFrame` keep firing at the display rate
   while the page's main thread is busy, and while the tab is hidden? The
   answer decides whether a redraw source in the GPU-owner worker could
   outlive page jank. Not found in any source read here.
4. Should wasmer-gui's redraw timestamp be the rAF argument or
   `performance.now()` at delivery? They differ by the time the callback
   waited, and only the first is stable across callbacks of one frame.
5. Is an estimated present time useful enough to cadence 24 and 30 fps
   content on 60 and 120 Hz displays, or does the guest do as well with the
   rAF time and a measured interval it computes itself? If the latter, the
   wasmer-gui request shrinks to "document the timestamp".
6. For the copy form in Nauta's GPU owner: is an ordered asynchronous command
   acceptable to WebCore's `drawImage(video)` and `texImage2D(video)` paths,
   which need the pixels before the call returns?
7. Safari: worker rAF is listed as available since March 2023, but JSPI and
   `VideoFrame` to WebGPU are the gaps the design already lists; nothing here
   changes them.
8. gst.wasm's `g_main_context_iterate` is called with blocking allowed inside
   an Emscripten main-loop callback; whether that ever blocks the runner's
   event loop was not established.
