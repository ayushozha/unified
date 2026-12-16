# Emscripten on threads, blocking and real-time: what applies to a host ring and a blocked guest

Research for `docs/plans/wasmer-media.md` (design of 2026-11-11). Topic: the
four mechanics the browser host depends on (a guest blocked in `Atomics.wait`,
a host-owned worker that owns WebCodecs objects, an audio ring in shared
memory drained by a worklet, clock snapshots published from the page thread),
checked against how Emscripten handles the same mechanics.

**Tags.** [V] = read in source or official documentation, cited as
`path:line` or URL. [I] = inferred from what was read.

**Path shorthand.**
- `EM/` = `third_party/emsdk/upstream/emscripten/` (local checkout).
- `DOC/` = `https://raw.githubusercontent.com/emscripten-core/emscripten/6.0.0/site/source/docs/`
  (the checkout ships no `site/` directory, so the `.rst` sources were read
  from the upstream `6.0.0` tag; line numbers are of those files).
- `SDL3/` = `https://raw.githubusercontent.com/libsdl-org/SDL/release-3.4.2/`
  (the version `EM/tools/ports/sdl3.py:12` pins; the source is not in the
  local cache).
- `DESIGN` = `docs/plans/wasmer-media.md`.

**Version caveat.** `EM/emscripten-version.txt` says `6.0.0`, and
`EM/ChangeLog.md:21` heads that section "6.0.0 (in development)"
(revision `afa15e0c`, `EM/emscripten-revision.txt`). The docs were read at
the upstream tag and may differ in detail from the local tree. [V]

Nothing was built or run for this report.

---

## 0. Findings in one page

1. **The design's reason for a host-owned media worker is exactly the one
   Emscripten documents**, and Emscripten's remedy has the same shape: the
   object whose callbacks need an event loop lives on a thread that never
   blocks, and the blocked thread is woken through shared memory. [V] §1
2. **One sentence of the design is wrong as written.** Emscripten ships, as
   a documented and tested feature, Wasm code running *on* the AudioWorklet
   thread, in pull mode, sharing the program's memory. "A Wasm guest cannot
   run on" that thread is false; "a WASIX guest must not" is the defensible
   claim, for reasons Emscripten's own restrictions spell out. [V] §3.1, §9
3. **The ring should not live in a growable Wasm memory.** The SDK module's
   memory is shared and can grow to 4 GiB. Emscripten's worklet path lives
   in such a memory and pays for it on every render quantum: a buffer
   identity check and, after a growth, rebuilding up to 64 typed-array
   views on the real-time thread. Its growth test for worklets is manual
   only. [V] §2
4. **Emscripten has no ring helper, no position clock and no latency API.**
   `webaudio.h` exposes neither `currentTime`, `outputLatency` nor
   `getOutputTimestamp`. The design's position snapshot has no Emscripten
   prior art to copy; it goes beyond it. [V] §3.3
5. **The AudioWorklet scope has no `performance.now()`.** Emscripten falls
   back to `Date.now` there. So a worklet cannot stamp host time; the split
   the design already has (worklet counts frames, page maps to a clock) is
   forced, not chosen. [V] §3.3
6. **A worklet can wake a worker blocked in a futex wait.** Emscripten tests
   it. This makes "`AudioOutputWritable` is paced by ring consumption, not
   by timers" implementable with no timer and no page-thread hop. [V] §3.2
7. **Resuming audio must happen in the page's own event handler.**
   Emscripten documents that an input event forwarded to another thread
   loses the right to resume audio. Confirms the page half. [V] §4
8. **The render quantum is not 128 any more.** Emscripten 6.0.0 passes
   `renderSizeHint` and reads `renderQuantumSize`, falling back to 128. [V]
   §3.3
9. **Hidden tabs:** everything Emscripten ships for audio outside its
   worklet API is timer-paced on the main thread and is documented to starve
   or stop when hidden. A consumption-paced ring avoids the whole class. [V]
   §5
10. **JSPI stays "experimental" in Emscripten 6.0.0; Asyncify costs about
    50%.** Emscripten 5.0.0 added the same trick the design uses to avoid
    both: a background thread blocks while another thread's event loop
    completes the promise. [V] §6
11. **Emscripten has nothing for video or frame budgets.** No WebCodecs
    binding, no frame-lifetime concept; frame pacing is
    `requestAnimationFrame` on a thread that returns to its event loop. [V]
    §8

---

## 1. How a blocked pthread receives work, and what happens to JS callbacks

### 1.1 The mechanism

Each pthread has a *mailbox*, a task queue other threads append to
(`EM/system/lib/pthread/thread_mailbox.c:93-114`) [V]. After appending, the
sender notifies the target in one of two ways:

- If the target has armed `Atomics.waitAsync` on a word of its own thread
  struct (`waiting_async` set), the sender issues `memory.atomic.notify` on
  that word (`thread_mailbox.c:109-110`; armed in
  `EM/src/lib/libpthread.js:1315-1330`) [V].
- Otherwise it posts a `CMD_CHECK_MAILBOX` message
  (`thread_mailbox.c:111-112`, `libpthread.js:1339-1356`) [V].

Both arrive as an **event-loop task** on the target: a promise reaction
(`wait.value.then(checkMailbox)`, `libpthread.js:1327`) or an `onmessage`
handler. A thread that is inside C code, whether computing or parked in
`memory.atomic.wait32`, runs neither. The task-queue source says so in its
own words: the target "receives an event that will cause it to execute the
queue when it next returns to its event loop"
(`EM/system/lib/pthread/em_task_queue.c:24-26`) [V].

The mailbox is therefore drained only at these points [V]:

| Where | What runs | Source |
|---|---|---|
| The thread returns to its JS event loop | `checkMailbox` → `_emscripten_check_mailbox` | `libpthread.js:1293-1312`, `thread_mailbox.c:74-91` |
| The thread calls `emscripten_proxy_execute_queue` / `emscripten_current_thread_process_queued_calls` | the named queue | `EM/system/include/emscripten/proxying.h:40-43`, `EM/system/lib/pthread/library_pthread.c:94-96` |
| The thread calls `emscripten_thread_sleep` | system queue before, between and after futex slices | `library_pthread.c:65-86` |
| **Main runtime thread only:** any `emscripten_futex_wait` | system queue, through `_emscripten_yield` | `EM/system/lib/pthread/emscripten_yield.c:34-51`, `emscripten_futex_wait.c:88, 204` |

The last row is special-cased on both sides. `_emscripten_yield` processes
queued calls only `if (emscripten_is_main_runtime_thread())`
(`emscripten_yield.c:34`), and the proxying code wakes a futex-blocked
target only when it is the main runtime thread and the queue is the system
queue (`EM/system/lib/pthread/proxying.c:167-180`) [V]. **A background
pthread blocked in a futex wait is not woken for proxied work and does not
run it.** [V]

Because the system queue can run inside any blocking libc call on the main
thread, its tasks are restricted: work on it "must be nonblocking and safe
to run at any time, similar to a native signal handler"
(`proxying.h:35-38`) [V].

Wake-up without a lost notification uses a small protocol worth knowing
(`emscripten_futex_wait.c:176-191`, `emscripten_futex_wake.c:54-72`) [V]:
the waiter publishes the address it is about to wait on in
`self->wait_addr` with a compare-and-swap; a notifier sets `NOTIFY_BIT` in
that word and then calls `futex_wake` on the published address in a loop
until the waiter clears the word; a waiter that finds `NOTIFY_BIT` already
set skips the wait. This is needed because the notifier does not know which
address the target sleeps on. A design whose waiters always sleep on one
known epoch word (wasmer-gui's) does not need it. [I]

### 1.2 The documented consequence for JS callbacks

Emscripten states the hazard in four places. The decisive lines:

- Messages to a worker: the posted function runs "only after it yields back
  to its event loop", and if the worker "executes an infinite loop that
  never yields, then the function pointer will never be called"
  (`EM/system/include/emscripten/wasm_worker.h:87-90`) [V].
- Audio: the application "needs to yield to the Javascript main loop for
  audio processing to take place"; a polling loop "will block indefinitely"
  (`DOC/porting/Audio.rst:39-42`). The stated cause: native OpenAL owns
  threads, and "This is **not** the case in Emscripten"
  (`Audio.rst:49-51`) [V].
- Thread start: a new worker "will only run after you return to the event
  loop" (`DOC/porting/pthreads.rst:129-132`) [V].
- Async lock acquisition in a worker: with it "you cannot utilise an
  infinite loop programming model"
  (`EM/system/include/emscripten/threading_primitives.h:87-92`) [V].

WebSocket is the closest analogue to WebCodecs output (a JS object whose
data arrives by callback). The header tells the user to create the socket
on the main thread when "running your own main loop in the pthread", and
that binding it to the creating thread is only right for "an event based
thread" (`EM/system/include/emscripten/websocket.h:91-95`). The
implementation goes further: every function is `__proxy: 'sync'` and a
comment records that "currently all WebSocket connections are created on
the main thread" (`EM/src/lib/libwebsocket.js:278, 296`) [V].

Emscripten has no WebCodecs binding at all (no match for `VideoDecoder`,
`AudioDecoder`, `VideoFrame` or `WebCodecs` under `EM/src`,
`EM/system/include`, `EM/system/lib`, `EM/tools/ports`) [V, by absence].

### 1.3 Is the design's reasoning Emscripten's?

Yes, and so is the remedy.

- The design: "WebCodecs callbacks are event-loop tasks, so they cannot run
  in a worker that is blocked. The decoders therefore live in a worker that
  runs no guest" (`DESIGN:942-945`).
- Emscripten: proxying exists for "wrapping asynchronous JS tasks with a
  synchronous interface"; the caller proxies the task "to a dedicated worker
  thread" and waits until that thread marks it complete, "possibly after
  returning multiple times to the JS event loop"
  (`DOC/api_reference/proxying.h.rst:12-15`) [V].

Emscripten 5.0.0 then made this the default for async JS library
functions: one marked both `__proxy: 'sync'` and `__async: 'auto'` returns a
promise on the main thread while the calling thread blocks, so "background
threads can block on proxied work even without ASYNCIFY enabled"
(`DOC/porting/pthreads.rst:61-70`; `EM/ChangeLog.md:202-206`) [V]. That is
the design's "decode, events and audio need no JSPI" (`DESIGN:946`) stated
by the toolchain.

Two differences, both in the design's favour [I]:

1. Emscripten's owner is, by default, the **page main thread**, which its
   own docs then tell users to keep idle (`pthreads.rst:113-117`). The
   design uses a worker that does nothing else, which matches the
   "dedicated worker thread" wording, not the default.
2. Emscripten wakes a *sleeping event-loop thread* with `Atomics.waitAsync`,
   not `postMessage`, where the browser supports it
   (`libpthread.js:1315-1330`). The design needs this in the other
   direction too: `Decode` from a guest writes a chunk into a shared ring
   and must wake the media worker. Nauta's own GPU owner already does it
   this way (`tools/wasix/browser-page/shared-gpu-owner.js:11, 44`) [V].

What Emscripten learned about `Atomics.waitAsync` that the media worker
inherits [V]:

- Chrome before 91 shipped a faulty `waitAsync`; Emscripten's polyfill polls
  with `setTimeout(…, 10)` (`EM/src/lib/libatomic.js:17-45`). A polled
  fallback is throttled in a hidden tab (§5) [I].
- A pending `waitAsync` keeps its promise alive; cancelling one means
  notifying the address, which wakes every other waiter on it
  (`EM/system/include/emscripten/atomic.h:278-296`, citing
  WebAssembly/threads issue 176). The docs call the async wait family "a
  difficult footgun" (`DOC/api_reference/wasm_workers.rst:322-324`).
- Notifications are coalesced with a three-state flag
  (`NOTIFICATION_NONE / PENDING / RECEIVED`) so that many enqueues cause one
  wake and no enqueue is missed (`thread_mailbox.c:83-87, 102-114`;
  `em_task_queue.c:218-226, 248-256`).

---

## 2. Memory growth with a shared memory

### 2.1 What breaks

- Typed-array views cannot be resized, so growing memory "means we replace
  the JS typed array views" (`EM/src/settings.js:218-219`, the
  `ALLOW_MEMORY_GROWTH` text) [V].
- A **shared** buffer is not detached by growth. The threads proposal says
  the buffer "is never detached when `m` is shared, even when `m.grow` is
  performed"
  (https://raw.githubusercontent.com/WebAssembly/threads/main/proposals/threads/Overview.md
  lines 476-478) [V]. So an old view keeps working for the old address
  range; what fails is any address beyond the old length. Emscripten's docs
  describe exactly that symptom: "views being smaller than memory"
  (`DOC/porting/pthreads.rst:158`) [V].
- Only the thread that grew learns of it (`emscripten_notify_memory_growth`
  runs `updateMemoryViews()` on the calling thread,
  `EM/src/lib/libcore.js:362-371`). Every other thread has to poll [V].
- Emscripten's poll: a post-link pass rewrites *every* `HEAPxx` reference in
  the JS into `(growMemViews(), HEAPxx)`
  (`EM/tools/acorn-optimizer.mjs:1081-1083, 1117-1119`; applied at
  `EM/tools/link.py:2289-2291`), where `growMemViews` compares
  `wasmMemory.buffer` with the cached view's buffer and rebuilds all views
  on a mismatch (`EM/src/runtime_common.js:15-23`) [V].
- The cost is announced at link time: "-pthread + ALLOW_MEMORY_GROWTH may
  run non-wasm code slowly" (`link.py:491-492`), and in the docs: this
  "causes JS accessing the Wasm memory to be slow", noticeable when JS "does
  large amounts of memory reads and writes"; external code using
  `Module.HEAP*` directly "may encounter problems"
  (`pthreads.rst:158`) [V].
- The intended fix, growable SharedArrayBuffers
  (`WebAssembly.Memory.prototype.toResizableBuffer`), is still marked
  experimental in 6.0.0 (`settings.js:2192-2196`) and needs Chrome 144,
  Firefox 145 or Safari 26.2 (`EM/tools/feature_matrix.py:138-144`) [V].

### 2.2 What Emscripten's audio worklet does

It runs in the **program's own memory**. The bootstrap message posts the
module and `wasmMemory` to the worklet scope
(`EM/src/lib/libwebaudio.js:249-267`) and the processor marshals audio
through views onto the worklet's own stack
(`EM/src/audio_worklet.js:64-81`) [V].

What they had to do about growth [V]:

- At the top of every `process()` call, under `ALLOW_MEMORY_GROWTH`:
  compare `HEAPF32.buffer` with the cached views' buffer and, on a
  mismatch, rebuild the views (`audio_worklet.js:103-109`). The view count
  is up to 64 (`audio_worklet.js:46-51`). That is allocation of JS objects
  on the real-time thread at the moment after a growth, in a runtime whose
  stated goal is "no temporary JavaScript level VM garbage"
  (`DOC/api_reference/wasm_audio_worklets.rst:20-24`).
- Every `HEAPF32` access in that file is additionally wrapped by
  `growMemViews()` (§2.1), so the `wasmMemory.buffer` getter is read several
  times per quantum [I from V].
- The comment there reads "TODO: add support for GROWABLE_ARRAYBUFFERS"
  (`audio_worklet.js:105`).
- The growth test (`EM/test/webaudio/audioworklet_memory_growth.c`) is
  registered only in the interactive, manually run suite
  (`EM/test/test_interactive.py:349-353`); the automated browser suite has
  no worklet growth test (`grep memory_growth EM/test/test_browser.py`
  finds only pthread tests at 4655, 4671).

### 2.3 What this means for the design's ring

Three candidate homes:

| Home | Verdict | Why |
|---|---|---|
| The guest's linear memory | No | The house rule already forbids it: the host "never keeps a guest pointer" (`DESIGN:183-184`). Emscripten shows the cost of the alternative (§2.2). |
| The SDK module's memory ("Rust, inside the SDK module", `DESIGN:938-939`) | Risky | That memory is linked `--shared-memory --max-memory=4294967296` (`third_party/wasmer-sdk-upstream/js/scripts/build-wasm.mjs:49-53`) [V], so it grows. The worklet is not an instance of the SDK module and holds a raw view; it is in the position of Emscripten's "external code" (§2.1). |
| A separate fixed-length `SharedArrayBuffer` per stream | Recommended | No growth, no polling, nothing to rebuild on the real-time thread; lifetime is the stream's. |

If the ring stays in the SDK memory for the sake of sharing Rust code with
wasmer-gui, it is safe only under rules the design must then state [I, from
the spec text in §2.1]:

1. The ring is allocated once per stream and never moved or reallocated.
2. The worklet receives the `SharedArrayBuffer` captured *after* the
   allocation (so the ring's range is inside that buffer's length) plus a
   byte offset, and builds its views once.
3. The worklet never reads `memory.buffer` again. The spec guarantees the
   old buffer keeps aliasing the memory.
4. Requesting a longer ring (the design allows it, `DESIGN:739-740`) creates
   a new ring and a new handshake, never a resize in place.

A separate SAB costs nothing extra on the write path: PCM comes from the
guest's memory, which is a different memory from the SDK's, so the `Write`
import is one typed-array `set` either way [I].

The same lesson applies on the *read* side of `Write`/`Decode`: the host's
view of the guest's memory goes short when another guest thread grows it.
The host must re-derive its view when a bounds check fails, not fail the
call [I, from `pthreads.rst:158`].

---

## 3. Lock-free rings between a worker and an AudioWorklet

### 3.1 What Emscripten itself offers: a pull callback into Wasm, not a ring

Emscripten's Wasm Audio Worklets API instantiates the same Wasm module, on
the same shared memory, inside the `AudioWorkletGlobalScope`, and calls a C
function pointer once per render quantum:

- `EmscriptenWorkletNodeProcessCallback`, invoked through
  `emscripten_create_wasm_audio_worklet_node`
  (`EM/system/include/emscripten/webaudio.h:139, 169-172`); the call site is
  `audio_worklet.js:235` [V].
- The docs name the model: "the audio worklet node processing is pull-mode
  callback based", on "a dedicated separate audio processing thread with
  real-time processing priority", one per `AudioContext`
  (`wasm_audio_worklets.rst:61-72`) [V].
- Present since 3.1.32 (`EM/ChangeLog.md:1352`) [V].

So Emscripten's answer to "how does Wasm produce audio" is the one the
design rejects. The restrictions it documents are the real argument against
doing it with a WASIX guest [V]:

| Restriction on code in the worklet | Source |
|---|---|
| No `memory.atomic.wait`: the wait wrappers "cannot be used on the main browser thread, or in Audio Worklets" | `EM/system/include/emscripten/atomic.h:203-206` |
| `emscripten_futex_wait` therefore busy-waits there | `EM/system/lib/pthread/emscripten_futex_wait.c:160-164`; flag defined as `!ENVIRONMENT_IS_WEB && !ENVIRONMENT_IS_AUDIO_WORKLET`, `emscripten_thread_state.S:91-98` |
| Must "execute as quickly as possible and be non-blocking"; a custom loop "is not possible" | `wasm_audio_worklets.rst:68-72` |
| A dedicated, caller-allocated stack, 16-byte aligned; examples use 2 to 4 KiB | `webaudio.h:76-84`; `EM/test/webaudio/audioworklet_emscripten_locks.c:13-14` |
| No `postMessage`/`addEventListener` at global scope; a bootstrap processor exists only to obtain a `MessagePort` | `audio_worklet.js:5-13, 258-300`; `EM/src/lib/libwasm_worker.js:150-152, 178-181` |
| No `performance.now()`, no `TextDecoder`, no fetch | `EM/src/lib/libcore.js:1374-1387`; `libwebaudio.js:4-6`; `wasm_audio_worklets.rst:30-36` |
| One worklet thread per context; call the start function once | `webaudio.h:76-79`; `libwebaudio.js:187` |
| Runs as a Wasm Worker, never as a pthread, even in a `-pthread` build | `wasm_audio_worklets.rst:26-28` |
| Message passing to and from it is "relatively slow", has "a really high latency cost" and generates JS garbage | `webaudio.h:185-193` |

Two further facts matter for a WASIX host [V]:

- The API is main-thread only. `libwebaudio.js` has no `__proxy` annotation
  on any function and constructs `new AudioContext(...)` directly
  (`libwebaudio.js:89-120`), and Wasm Workers (which `-sAUDIO_WORKLET`
  requires, `libwebaudio.js:1-3`) list `-sPROXY_TO_PTHREAD` as unsupported
  (`wasm_workers.rst:425-429`). A program that runs `main()` off the page
  thread, as Nauta's Emscripten build did (`CLAUDE.md`, "Threads"), cannot
  use Emscripten's worklet API as shipped. [I from V]
- A latent hazard: the busy-wait path that worklets are routed into is
  documented as main-thread only ("It is not thread-safe to be called from
  any other thread", `emscripten_futex_wait.c:36-39`) and uses one global
  slot, `_emscripten_main_thread_futex`. Only the explicit spin lock is
  tested from a worklet. [I from V]

### 3.2 Primitives Emscripten documents for the worklet side

- **Locks:** the test that defines "audio worklet compatible functions"
  lists `emscripten_lock_init`, `emscripten_lock_busyspin_wait_acquire`,
  `emscripten_lock_release` and `emscripten_get_now`
  (`audioworklet_emscripten_locks.c:5-11`). The spin variant "will burn CPU
  cycles attempting to acquire the lock"
  (`threading_primitives.h:45-56`); it is a bare compare-and-swap loop
  (`EM/system/lib/pthread/emscripten_thread_primitives.c:41-55`). The
  locks have no owner tracking: "any thread can call this function to
  release a lock" (`threading_primitives.h:104-109`) [V].
- **Atomics:** the docs' second synchronisation option is plain "lock-free
  atomics operations" on shared memory (`wasm_audio_worklets.rst:190`) [V].
- **Wake from the worklet:** `audioworklet_worker.c` tests that "an
  audioworklet can emscripten_futex_wake() a waiting worker"
  (`EM/test/webaudio/audioworklet_worker.c:7-10, 24, 30-35`; in the
  automated suite, `EM/test/test_browser.py:5476-5479`) [V].
- **A ring helper:** none. There is no SPSC queue in
  `EM/system/include/emscripten/` or `EM/system/lib/wasm_worker/` [V, by
  absence].

What Emscripten's ports do instead of a ring [V]:

| Port | Mechanism | Source |
|---|---|---|
| SDL 1 (`libsdl.js`) | Schedules `AudioBufferSourceNode`s against `currentTime`; 50 ms fixed delay; 5 buffers queued; refilled from both `requestAnimationFrame` and `setTimeout` because "setTimeouts alone have very poor granularity" | `EM/src/lib/libsdl.js:2434, 2440, 2442-2448, 2532-2555` |
| SDL 2 / SDL 3 | `ScriptProcessorNode` on the page thread; every device operation is `MAIN_THREAD_EM_ASM` | `SDL3/src/audio/emscripten/SDL_emscriptenaudio.c:42, 261-274, 314-315` |
| OpenAL | `setInterval` every 25 ms, scheduling 100 ms ahead | `EM/src/lib/libopenal.js:20-21, 2206` |
| Nauta's Emscripten-era MSE sink | `AudioBufferSourceNode` scheduling, up to 180 ms ahead, 32 packets, 64 nodes | `docs/research/napi/wasm-media-source-2026-10-01/README.md:26-29, 77-82` |

None is a shared-memory ring drained by a worklet. The design's audio path
is ahead of anything Emscripten ships. [I]

### 3.3 Patterns on the web, and the numbers they give

- **Chrome's "Audio Worklet design pattern" article**
  (https://developer.chrome.com/blog/audio-worklet-design-pattern) [V]:
  a worker and an `AudioWorkletProcessor` share `SharedArrayBuffer`s (sample
  buffers plus a separate states array of indices); the worker "waits for
  this field to be touched by AudioWorkletProcessor" and the processor
  "must not be synchronously blocked". It reconciles a 128-frame quantum
  with a 512-frame kernel through a ring, and warns that this "does not
  give more time to run the given script code". It also warns that
  compiling a Wasm module inside the worklet during rendering can glitch.
- **ringbuf.js** (https://github.com/padenot/ringbuf.js) [V, README]: a
  wait-free single-producer single-consumer ring for exactly this hop; its
  listed uses include feeding PCM decoded in a worker to an AudioWorklet
  and porting push-style APIs such as `SDL_QueueAudio`. It needs the
  COOP/COEP headers. The README gives no recommended size.
- **Render quantum.** Emscripten: the callback runs for N frames, "always
  128 in the 1.0 Web Audio API, though with the 1.1 API"
  `emscripten_create_audio_context()` takes a `renderSizeHint`
  (`wasm_audio_worklets.rst:54-59`). Implementation: the hint is passed to
  the constructor (`libwebaudio.js:98-107`; `webaudio.h:30-40`), and the
  size is read back as `renderQuantumSize || 128`
  (`libwebaudio.js:79-81`). The processor records it per instance and notes
  it "will be variable in the 1.1 spec" (`audio_worklet.js:38-43`). The
  spec: `renderSizeHint` "is a hint that might not be honored"; `"hardware"`
  asks the user agent to choose (https://webaudio.github.io/web-audio-api/)
  [V].
- **Ring size.** Neither Emscripten nor the two web sources states one.
  The only numbers in Emscripten are the timer-paced ones in §3.2 (50 ms
  delay with 5 buffers; 100 ms lookahead; Nauta's 180 ms) [V]. They size
  for timer jitter, not for a stalled producer, so they are a floor, not a
  recommendation, for a design that wants to survive a 0.44 to 0.99 s stall
  (`DESIGN:738-739`) [I].
- **Clock and position.** Emscripten's Web Audio header has **no**
  `currentTime`, `currentFrame`, `outputLatency`, `baseLatency` or
  `getOutputTimestamp` (no match in `webaudio.h`, `libwebaudio.js`,
  `audio_worklet.js`) [V, by absence]. The C callback receives sample
  frames and parameters only (`webaudio.h:139`). Emscripten programs that
  need a position count frames themselves.
  - The spec defines `getOutputTimestamp()` as a pair: `contextTime` on the
    `currentTime` timeline and `performanceTime` on a `Performance`
    timeline, both zero before the first block is rendered
    (https://webaudio.github.io/web-audio-api/) [V].
  - `AudioWorkletGlobalScope` "does not have performance.now()"
    (`libcore.js:1374-1387`, citing WebAudio/web-audio-api issues 2413 and
    2527); Emscripten substitutes `Date.now`, which is not monotonic and
    has millisecond resolution (`libcore.js:1404-1408, 1417-1419`) [V].
  - Each worker has its own `performance.now()` origin. Emscripten's
    pthreads add `performance.timeOrigin` to make clocks comparable
    (`libcore.js:1368-1372`); Wasm Workers do not, and the docs say to
    "avoid comparing resulting values across Workers"
    (`wasm_workers.rst:228-236`) [V].

Consequence for the design's snapshot (`DESIGN:718-726`) [I]:

1. The **worklet** can publish only frame counts: frames consumed from the
   ring, frames of silence inserted, and its own `currentFrame`.
2. The **page** is the only place that can call `getOutputTimestamp()` and
   read `outputLatency`. It publishes the mapping from context time to
   `performance` time.
3. The mapping lands on the *page's* time origin. Converting to the guest's
   monotonic clock needs both `timeOrigin` values, as in Emscripten's
   pthread clock.
4. Two writers, one reader, no locks: each writer needs its own sequence
   counter (a seqlock) so the guest never reads a torn snapshot. Neither
   the worklet nor the page may take a lock (§4).

---

## 4. The main thread cannot block: how Emscripten copes, and the page half

### 4.1 Emscripten's handling [V]

- `Atomics.wait` "doesn't work" on the main thread; pthread primitives
  "use a busy-wait on the main browser thread, which can make the browser
  tab unresponsive, and also wastes power" (`pthreads.rst:89-96`). The
  runtime detects the ability to block by trying a zero-length wait
  (`libpthread.js:736-742`) and spins in
  `futex_wait_main_browser_thread` (`emscripten_futex_wait.c:32-136`).
- The spin loop must service proxied work "to avoid deadlocks"
  (`emscripten_futex_wait.c:77-78`) and then re-check the futex value by
  hand because of re-entrancy (`:93-129`).
- Long waits on the main thread deadlock: "If the main thread blocks while
  a worker attempts to proxy to it, a deadlock can occur"
  (`pthreads.rst:98-105`). `pthread_join` and `pthread_cond_wait` call
  `emscripten_check_blocking_allowed`
  (`EM/system/lib/libc/musl/src/thread/pthread_join.c:58`,
  `pthread_cond_timedwait.c:81`), which warns, or aborts when
  `ALLOW_BLOCKING_ON_MAIN_THREAD=0` (`libpthread.js:949-961`;
  `settings.js:1683-1690`).
- `PROXY_TO_PTHREAD` exists to leave "the main browser thread to focus only
  on receiving proxied events" (`pthreads.rst:113-117`;
  `settings.js:1129-1145`).
- Workers cannot be created while the creating thread is running code; the
  thread "must regularly yield back to the browser event loop for Worker
  initialization to occur" (`settings.js:1612-1618`). Hence
  `PTHREAD_POOL_SIZE`, and the runtime's warning that an exhausted pool
  "might result in a deadlock" (`libpthread.js:565-567`).

### 4.2 What must still happen on the page thread, mapped to the page half

| Duty | How Emscripten does it | In the design's page half |
|---|---|---|
| Create the `AudioContext` | Main thread only; `libwebaudio.js:89-120` has no proxying [V] | Yes: "the `AudioContext`, the worklet" (`DESIGN:955-956`) |
| Load the worklet module | `audioWorklet.addModule(...)` is a promise (`libwebaudio.js:219-270`) [V] | Must be done before a guest can block on it; see §6.3 |
| Resume after a gesture | `emscripten_resume_audio_context_*`, to be called "inside a user event handler" (`webaudio.h:53-56`). The legacy helper registers `keydown`, `mousedown`, `touchstart` on the document and canvas (`libcore.js:1735-1743`) [V] | "resumes the context inside every activation event" (`DESIGN:734-735`) |
| Why it cannot be forwarded | Sending input events to another thread "prevents security sensitive operations, like fullscreen requests, pointer locking and audio playback resuming, since handling the input event is detached from the event callback context" (`wasm_workers.rst:248-250`) [V] | Confirms: the guest cannot be the one to resume |
| Context state | Four states: `suspended`, `running`, `closed`, `interrupted` (`webaudio.h:45-49`; `libwebaudio.js:146`) [V] | The design names only `Blocked`; see §9 |
| Canvas | Transferred to a thread once, at thread creation: "this is the only chance" (`settings.js:1140-1144`; `libpthread.js:799-912`) [V] | wasmer-gui's page half, unchanged |
| Input | Copied and queued to the target thread's system queue (`EM/system/lib/html5/callback.c:28-44`), so it is handled only when that thread drains (§1.1) [V] | wasmer-gui's shared-memory record queue |
| `getOutputTimestamp`, `outputLatency` | Not wrapped at all [V] | Page half, published to shared memory (§3.3) |

The page half inherits the main thread's rule: it may not wait. wasmer-gui
already holds to that ("every shared lock is a try-lock spin",
`siblings.md` §3a). Emscripten's experience adds the reason the *worklet*
must not either: its only usable lock spins, has no owner, and a guest
thread killed or descheduled while holding it would hang the real-time
thread. The audio ring and the snapshot must be lock-free on all three
sides. [I]

---

## 5. Timers, throttling and hidden tabs

### 5.1 What Emscripten documents or works around [V]

- `requestAnimationFrame` stops and `setTimeout` slows when hidden: browsers
  "will typically stop calling `requestAnimationFrame` callbacks, but
  `setTimeout`-based main loop will continue to be run, although with
  heavily throttled intervals"
  (`DOC/api_reference/emscripten.h.rst:447`).
- OpenAL gives up in the background on purpose: when the main loop is
  rAF-driven and the document is not visible, the scheduler returns early
  "to avoid updating audio altogether when in the background"
  (`libopenal.js:89-94, 109-111`).
- SDL 1 refills from both rAF and timers because timers alone are too
  coarse (`libsdl.js:2442-2448`), and logs when "Audio callback had
  starved" (`libsdl.js:2534-2536`).
- SDL 2/3, when autoplay is blocked, run a `setInterval` at the device
  period that calls the application's audio callback into a buffer that is
  thrown away, "so the app can make progress and/or avoid flooding audio
  queues", and poll `navigator.userActivation.hasBeenActive` there to call
  `resume()` (`SDL3/src/audio/emscripten/SDL_emscriptenaudio.c:276-293`).
- The `Atomics.waitAsync` polyfill is a 10 ms `setTimeout` poll
  (`libatomic.js:44, 57`).
- Busy-sleeping on the main thread "will spin up the CPU at 100%"
  (`EM/system/include/emscripten/threading.h:54-61`).

Emscripten documents nothing about worker timers in hidden pages, and
nothing about the worklet in a hidden page beyond the statement that it
runs on the browser's audio thread (`wasm_audio_worklets.rst:61-66`).

### 5.2 Chrome's rules (official article) [V]

From https://developer.chrome.com/blog/timer-throttling-in-chrome-88:

- A page that is visible, or that "has made noise in the past 30 seconds",
  gets minimal throttling (4 ms clamp after a chain of 5).
- A hidden page otherwise has its timers checked once per second.
- A page hidden for more than 5 minutes, with a timer chain of 5 or more,
  silent for 30 seconds and not using WebRTC, has them checked once per
  minute.
- "A silent audio track doesn't count" as noise.
- The article is about `setTimeout` and `setInterval` and does not say
  whether workers are covered.

### 5.3 Consumption-paced against timer-paced [I]

A pump whose only wake-up is the worklet's `Atomics.notify` on a shared
word has no timer anywhere in the audio path:

- the worklet runs on the audio thread for as long as the context runs;
- the guest's pump thread sleeps in `Atomics.wait`, which is not a timer;
- the worklet-to-worker wake is tested by Emscripten (§3.2).

Every timer-paced design in §3.2 needs the page thread's timers and so
degrades to one refill per second (or per minute) when the page is hidden
and counted as silent, which is the state a *muted* autoplaying video is
in.

What remains timer-driven in the design is the page's part of the clock
snapshot. If the page refreshes it from `setInterval` or rAF, it can be a
second or a minute stale in a hidden, silent tab; rAF-only refresh stops
entirely.

### 5.4 What the design should state about hidden tabs

1. **Audio output does not depend on any timer.** `AudioOutputWritable`
   comes from the worklet's notify. [I]
2. **The frame-count half of the position stays fresh when hidden** (written
   by the worklet each quantum). **The clock-mapping half may be stale**:
   by up to 1 s in a hidden page, up to 1 min once Chrome's intensive
   throttling applies. `GetPosition` should carry the age of the mapping,
   or the host time at which it was taken, and the guest extrapolates from
   frames. [I from §5.2]
3. **No `WindowRedrawRequested` arrives while hidden** (wasmer-gui:
   "none while the window is invisible", `siblings.md` §3a). The guest
   picks no frames, so a decoder fills its frame budget and stalls. That is
   the intended backpressure, but the audio pump must keep running on its
   own thread and must not wait on video. [I]
4. **A muted or blocked stream is "silent" to the browser.** The guest's
   monotonic-time clock (`DESIGN:733-734`) is then the only clock; timers
   on the page are throttled; nothing in the host may assume a page-thread
   tick. [I from §5.2]
5. **The fallback for a missing `Atomics.waitAsync` must not be a timer
   poll** in the media worker, or decode input stalls when hidden. Require
   `waitAsync` (Chrome 91 and later per `libatomic.js:10-22`) or use a
   `MessagePort` wake. [I]
6. **Whether worker timers are throttled in hidden pages is still not
   established.** Emscripten is silent; Chrome's article is silent; a 2018
   Blink intent proposed throttling background dedicated workers
   (https://groups.google.com/a/chromium.org/g/blink-dev/c/8xpEA-iNHwg) and
   its outcome was not verified here. Gate 3's "tab hidden 10 min"
   (`DESIGN` §11) should measure it. [V for the gap]

---

## 6. JSPI, Asyncify, and a worker that blocks

### 6.1 Status in Emscripten 6.0.0 [V]

| Mechanism | Status | Cost and restrictions | Source |
|---|---|---|---|
| Asyncify | Supported, works everywhere | "significant cost in terms of code size and speed"; overhead "something like 50% or so"; limited by indirect calls; manual lists are "error-prone" | `settings.js:789-800`; `DOC/porting/asyncify.rst:433-441, 470-473` |
| JSPI (`-sJSPI`) | "experimental"; "the future of ASYNCIFY"; `-sASYNCIFY=2` deprecated in its favour | No code-size cost; imports and exports must be listed (`JSPI_IMPORTS`, `JSPI_EXPORTS`); uses `WebAssembly.Suspending` / `WebAssembly.promising`, the API of Chrome 126 and later | `asyncify.rst:23-25, 411-419`; `settings.js:909-917`; `EM/ChangeLog.md:448, 820-822, 847`; `EM/src/lib/libasync.js:52, 65, 475` |
| A worker that blocks while another thread completes the promise | Stable (pthreads are "considered stable") and, since 5.0.0, automatic for `__proxy:'sync'` + `__async:'auto'` functions | Needs shared memory and COOP/COEP; the caller's own event loop does not run | `pthreads.rst:9, 61-70`; `ChangeLog.md:202-206` |

Shared restrictions on both suspending mechanisms [V]:

- **Re-entrancy.** While suspended, events fire and may call into compiled
  code. "It is *not* safe to start an async operation while another is
  already running" (`asyncify.rst:496-497`).
- **What may be on the stack (JSPI).** The proposal's suspending function
  "Traps if there are any frames of non-WebAssembly functions" between the
  promising export and the suspending import, and an import that suspends
  under an export not marked promising traps
  (https://raw.githubusercontent.com/WebAssembly/js-promise-integration/main/proposals/js-promise-integration/Overview.md
  lines 41, 206).
- **What may be on the stack (Asyncify).** Resuming "with compiled code on
  the stack" corrupts a later unwind; an assertion catches it
  (`asyncify.rst:504-519`).

New in this tree: `emscripten_atomic_wait_suspending`, a wait that yields
the event loop instead of blocking it, built from `Atomics.waitAsync` plus
JSPI or Asyncify (`EM/system/include/emscripten/atomic.h:304-309`;
`EM/system/lib/pthread/emscripten_atomic_wait_suspending.c:12-25`;
`libatomic.js:73-90`). It is the same construction as wasmer-gui's optional
suspending wait (`siblings.md` §3a) [V].

Browser availability of JSPI was not re-verified from a primary source in
this pass. A secondary search result says Chrome shipped it in 137; the
Firefox and Safari dates it gave are unconfirmed. `DESIGN:972` already
flags Safari as not established. [I]

### 6.2 What the Emscripten WebGPU bindings show

Dawn's Emscripten bindings (emdawnwebgpu, the replacement for
`-sUSE_WEBGPU`, `ChangeLog.md:449-450`) cannot wait without a suspending
mechanism: `emwgpuWaitAny` is implemented only under `#if ASYNCIFY` and
otherwise aborts with a TODO
(`third_party/webgpu-dawn/third_party/dawn/src/third_party/emdawnwebgpu/pkg/webgpu/src/library_webgpu.js:712-741`).
`wgpuSurfacePresent` aborts with "use requestAnimationFrame via html5.h
instead" (`:2668-2671`) [V]. Presentation in Emscripten happens when the
rendering thread returns to its event loop
(`DOC/api_reference/html5.h.rst:2029`, for WebGL) [V].

This matches `DESIGN:946-948`: the WebGPU half needs JSPI when the guest's
own worker owns the device; the media half does not.

### 6.3 Where "decode, events and audio need no JSPI" may not hold

The claim stands for the steady state. Emscripten's experience points at
the edges [I unless tagged]:

1. **Anything delivered to the guest's own worker.** A `VideoFrame` posted
   to the worker that owns the device (`DESIGN:952-954`) arrives as a
   message event. If that worker is the guest's and it is blocked, the
   frame is not received until it yields. The design already says so; the
   Emscripten rule (`wasm_worker.h:87-90`) is the reason.
2. **Lazy creation.** Emscripten's hardest-won rule is that a thread cannot
   synchronously wait for something whose creation needs an event-loop turn
   it has not given (`settings.js:1612-1618`; `pthreads.rst:129-144`). In
   the design the page creates the `AudioContext` and loads the worklet
   module, and the SDK creates the media worker. A guest that calls
   `AudioOutputCreate` and then blocks is safe only because the *page's*
   loop is free. Two conditions follow:
   - the media worker and any worker a stream needs are created by a thread
     whose loop is free, never from inside a guest import on the guest's
     worker (a nested worker created there does not start until the guest
     yields);
   - creation completes as a record, not as a blocking call. The design's
     house rules already give this (`DESIGN:185-186`).
3. **A second instance for the pump thread** (`DESIGN:204-205`) needs a
   second guest thread. That is the SDK's worker pool, subject to the same
   pre-creation rule; it is the SDK's problem, not the media ABI's.
4. **A guest that itself uses suspending waits.** JSPI's re-entrancy hazard
   exists only when something calls into the guest while it is suspended.
   The house rule "the host never calls the guest" (`DESIGN:71-73`) removes
   it. This is an argument for the rule that the design does not make.
5. **`Atomics.waitAsync` absent or faulty** in the media worker: the wake
   from guest to media worker degrades to polling (§1.3, §5.4 item 5).

None of these requires JSPI for decode, events or audio.

---

## 7. Mechanisms to copy, mistakes to avoid

### 7.1 Copy

| # | Mechanism | Source |
|---|---|---|
| C1 | Wake an event-loop thread with `Atomics.waitAsync` on a shared word, with a message fallback only for a thread that has not armed its wait yet | `libpthread.js:1315-1356`; `thread_mailbox.c:106-114` |
| C2 | Coalesce wake-ups with a three-state flag so N enqueues cost one notify and none is lost | `thread_mailbox.c:83-87, 102-108`; `em_task_queue.c:248-256` |
| C3 | Let the worklet wake a blocked worker directly with a notify on shared memory | `EM/test/webaudio/audioworklet_worker.c:30-35` |
| C4 | Pre-create every worker and load the worklet module before any thread can block on them | `settings.js:1612-1632`; `pthreads.rst:137-144` |
| C5 | Detect "can this thread block" by probing, not by environment name | `libpthread.js:736-742` |
| C6 | Take the render quantum from the context, fall back to 128; expose a render-size hint | `libwebaudio.js:79-81, 98-107`; `webaudio.h:30-40` |
| C7 | Resume the context inside the page's own gesture handler; also try at start when the document already has activation | `webaudio.h:53-56`; `wasm_workers.rst:248-250`; `SDL3/…/SDL_emscriptenaudio.c:279-283` |
| C8 | Report four context states including `interrupted` | `webaudio.h:45-49` |
| C9 | Make clocks comparable across threads by adding `performance.timeOrigin` | `libcore.js:1368-1372` |
| C10 | Block the caller while a free event loop completes the promise, instead of suspending the caller | `pthreads.rst:61-70` |
| C11 | Slice long waits so a blocked thread still notices kill and cancel | `library_pthread.c:65-86`; `emscripten_futex_wait.c:193-197` |
| C12 | Keep the worklet's per-quantum path free of allocation | `wasm_audio_worklets.rst:20-24`; `audio_worklet.js:64-81` |

### 7.2 Avoid

| # | Mistake | Source |
|---|---|---|
| A1 | Audio state in a growable memory, checked and rebuilt on the real-time thread | `audio_worklet.js:103-109`; `test_interactive.py:349-353` |
| A2 | Polling `memory.buffer` before every access as the growth strategy for hot JS | `acorn-optimizer.mjs:1081-1119`; `link.py:491-492` |
| A3 | Pacing audio from page timers or rAF | `libsdl.js:2442-2448`; `libopenal.js:89-94, 2206` |
| A4 | Putting every callback-bearing object on the page thread and then asking users to keep it idle | `libwebsocket.js:296`; `pthreads.rst:113-117` |
| A5 | A lock on the real-time thread: spin-only, no owner, unbounded if the holder dies | `threading_primitives.h:45-56, 104-109` |
| A6 | Routing worklets into a wait path written for the main thread only | `emscripten_futex_wait.c:36-39, 160-164` |
| A7 | Message passing as the audio control channel | `webaudio.h:185-193` |
| A8 | A timer-poll fallback for `Atomics.waitAsync` | `libatomic.js:23-45` |
| A9 | Work that "may be processed at any time inside system functions" with no rule on what it may do; Emscripten had to add a signal-handler rule and a recursion guard after the fact | `proxying.h:35-38`; `proxying.c:115-126` |
| A10 | Compiling or instantiating Wasm inside the worklet scope | Chrome design-pattern article (§3.3) |
| A11 | An audio API with no position, latency or clock | `webaudio.h` (absence, §3.3) |
| A12 | Feeding a blocked context from a fake timer and discarding the audio, without telling the application | `SDL3/…/SDL_emscriptenaudio.c:276-293` |

---

## 8. Video and frame budgets: what Emscripten has

Short, because the answer is "nothing" [V]:

- No WebCodecs binding and no `VideoFrame` handling anywhere in the
  toolchain (§1.2).
- No notion of a frame budget or of explicit frame close. The only bounded
  media queue in the tree is SDL 1's count of scheduled audio buffers
  (`libsdl.js:2440`).
- Frame pacing is `requestAnimationFrame` on a thread that returns to its
  event loop (`EM/src/lib/libhtml5.js:2377-2387`;
  `DOC/porting/emscripten-runtime-environment.rst:45-63`), or an explicit
  `emscripten_webgl_commit_frame()` for a WebGL context created with
  `explicitSwapControl` (`DOC/api_reference/html5.h.rst:2029, 2162`).
  WebGPU has no explicit commit in the bindings (§6.2).
- External textures enter the WebGPU bindings only as JS objects imported
  by hand (`importJsExternalTexture`, generated at
  `…/emdawnwebgpu/pkg/webgpu/src/library_webgpu.js:86-95, 187`); the JS
  side creates the `GPUExternalTexture`.

What the thread facts above imply for the design's video half [I]:

- "The guest picking a frame at each redraw" (`DESIGN:702-703`) is the only
  pacing model Emscripten has, and it has the weakness Emscripten documents:
  no redraw while hidden (§5.4 item 3).
- A frame budget enforced by the host and reported as `DecoderStalled`
  (`DESIGN:422-430`) has no Emscripten precedent. It is needed precisely
  because the design removes the garbage collector and the event-loop turn
  that a JS application gets for free.

---

## What this confirms in the wasmer-media design

1. **A host-owned media worker** (`DESIGN:932-933, 942-945`). Emscripten
   documents the same hazard (`wasm_worker.h:87-90`, `Audio.rst:39-42`) and
   the same remedy (`proxying.h.rst:12-15`), and built its WebSocket
   library that way (`libwebsocket.js:296`). [V]
2. **"Decode, events and audio need no JSPI"** (`DESIGN:946`). Emscripten
   5.0.0 adopted the same rule for async library functions called from
   background threads (`pthreads.rst:61-70`). [V]
3. **Records through shared memory plus `Atomics.notify`** (`DESIGN:944-945`).
   It is how Emscripten's own mailbox wakes threads (`thread_mailbox.c:109-110`),
   and Emscripten tests the worklet-to-worker case. [V]
4. **A page half for the `AudioContext`, resume and `getOutputTimestamp`**
   (`DESIGN:955-957`). Emscripten's audio API is page-thread only and its
   docs explain why resume cannot be forwarded (`wasm_workers.rst:248-250`).
   [V]
5. **"`AudioOutputWritable` is paced by ring consumption, not by timers"**
   (`DESIGN:716`). Every timer-paced audio path in Emscripten carries a
   documented starvation or background workaround (§5.1). [V]
6. **"Callbacks into the guest" rejected** (`DESIGN:168`). Emscripten's
   re-entrancy rule for suspended code (`asyncify.rst:496-497`) shows what
   the rule buys; a guest using suspending waits is safe only because the
   host never calls it. [V for the rule, I for the link]
7. **The host never keeps a guest pointer** (`DESIGN:183-184`). Emscripten's
   stale-view problem (§2.1) is what happens otherwise. [V]
8. **Creation and long operations complete as records** (`DESIGN:185-186`).
   This sidesteps Emscripten's "cannot wait for what needs an event-loop
   turn" class of deadlock (§6.3). [I]
9. **A position clock in the ABI** (`DESIGN:718-726`). Emscripten has none,
   and its ports each reinvent one from `currentTime` (§3.2, §3.3). [V]

## What this contradicts or weakens

1. **[V] The rejection of a pull callback rests on a false statement.**
   Design sentence (`DESIGN:169`): "CoreAudio and AudioWorklet pull on
   real-time threads a Wasm guest cannot run on".
   Emscripten runs the program's Wasm on the AudioWorklet thread, in pull
   mode, as a documented feature (`webaudio.h:139, 169-172`;
   `wasm_audio_worklets.rst:61-72`; `audio_worklet.js:235`). The rejection
   is still right, but for other reasons: the code there may not block
   (`atomic.h:203-206`), runs on a few KiB of dedicated stack
   (`webaudio.h:76-84`), has no messaging, clock or fetch (§3.1), and must
   be instantiated inside the worklet scope. Inferred on top of that [I]:
   the worklet thread cannot be terminated or paused the way a worker can,
   and a WASIX guest's libc, allocator locks and system calls meet none of
   these conditions. It also breaks the house rule that the host never
   calls the guest.
2. **[I, from V facts] The ring's home.** Design sentence
   (`DESIGN:938-939`): "shared memory        tables, the event queue, chunk
   and PCM rings (Rust, inside the SDK module, as wasmer-gui does)".
   The SDK memory can grow (`build-wasm.mjs:49-53`); Emscripten's worklet,
   which lives in a growable memory, checks and rebuilds views on the
   real-time thread and has only a manual test for it (§2.2). wasmer-gui's
   queue has no reader outside the SDK module; the PCM ring has one (the
   worklet), which changes the trade.
3. **[V] The list of activation events and the single `Blocked` state.**
   Design sentence (`DESIGN:734-735`): "The page half resumes the context
   inside every activation event (keydown, mousedown, pointerup,
   touchend)."
   Emscripten's helper listens for `keydown`, `mousedown`, `touchstart`
   (`libcore.js:1735-1743`); SDL 3 instead polls
   `navigator.userActivation.hasBeenActive` and resumes outside any handler
   (`SDL3/…/SDL_emscriptenaudio.c:279-283`). So a stream started *after*
   the user has already interacted need not wait for the next gesture.
   Emscripten also reports a fourth context state, `interrupted`
   (`webaudio.h:49`), which is not a gesture block and which the design's
   state list (`DESIGN:731-736`) does not name.
4. **[I] "One snapshot" has two writers in a browser.** Design sentence
   (`DESIGN:718-720`): "`GetPosition` returns how many of the guest's
   frames have been *heard*, the host time at which that was true, and the
   latency."
   The worklet has no `performance.now()` (`libcore.js:1374-1387`) and the
   page has no per-quantum frame count. The two halves are written at
   different times by different threads, and the page's half goes stale in
   a hidden tab (§5.4). The record needs to say how old its clock mapping
   is.
5. **[V] 128 is not a constant.** The design itself states no quantum, so
   no design sentence is at issue; the report it builds on does:
   "`process()` copies 128 frames out per call"
   (`docs/research/wasmer-media-2026-11-11/output-sync.md:812`, also `:694`,
   although `:678` mentions the hardware hint). Emscripten 6.0.0 already
   treats the size as per-context (`libwebaudio.js:79-81`;
   `audio_worklet.js:38-43`).
6. **[I] What `Blocked` does to the ring is unspecified.** Design sentence
   (`DESIGN:732-734`): "`Start` can leave the stream blocked and `play()`
   can reject, while the guest runs its clock from monotonic time."
   SDL's answer is to keep consuming and discard
   (`SDL3/…/SDL_emscriptenaudio.c:286-287`). If the design's ring instead
   holds what was written, the first sound after the gesture is stale by
   however long the block lasted.

## What the design should adopt

1. **Reword the pull-callback rejection** to the reasons in item 1 above,
   and cite Emscripten's Wasm Audio Worklets as the prior art that was
   considered and declined. [V]
2. **Put each PCM ring in its own fixed-length `SharedArrayBuffer`**, with
   the indices and counters in the same buffer. If the ring must stay in
   the SDK memory, adopt the four rules of §2.3. Either way the worklet
   never reads `memory.buffer` after setup. [I]
3. **Make the wake from the worklet a direct `Atomics.notify`** on a
   per-stream word, issued when the fill level crosses the low-water mark,
   not on every quantum and not through the page. Emscripten's test proves
   the primitive (§3.2). [V for the primitive, I for the policy]
4. **No locks on the worklet or the page side of any media structure**:
   single-producer single-consumer indices for the ring, a seqlock per
   writer for the snapshot. [I, from §3.2 and §4]
5. **Split the snapshot by writer and state its age.** Worklet: frames
   consumed, silence frames, `currentFrame`. Page: context-time to
   performance-time mapping, `outputLatency`, and the time the mapping was
   taken. Convert to the guest clock with both `timeOrigin` values
   (C9). [I]
6. **Read the render quantum from the context** and drain
   `outputs[0][0].length` frames per call; consider exposing a render-size
   or latency hint on stream creation (C6). [V]
7. **Add an `Interrupted` stream state** distinct from `Blocked` (C8), and
   attempt `resume()` at `Start` when the document already has user
   activation (C7). [V]
8. **Specify the ring under `Blocked`:** either the host discards at real
   time (SDL's behaviour) or it holds and the guest must reset on the
   transition to running. State which. [I]
9. **Pre-create the media worker and pre-load the worklet module** before
   the first guest starts, or at the latest from a thread whose event loop
   is free; never from inside a guest import on the guest's worker (C4).
   [V for the rule]
10. **Use `Atomics.waitAsync` with a coalescing flag for guest-to-media-worker
    wake-ups, and forbid a timer-poll fallback** (C1, C2, A8). [V]
11. **Write the hidden-tab contract of §5.4 into §7 and §9.2 of the
    design**, and add "worker timers when hidden" to gate 3. [I]
12. **State the lost-wake protocol** for any host wait on a word whose
    address the waker does not know; where one epoch word per instance is
    used, say so and rely on the value comparison in `Atomics.wait`
    (§1.1). [I]

## Open questions

1. Are `setTimeout`/`setInterval` in a dedicated worker throttled when the
   owning page is hidden, in current Chrome? Emscripten and Chrome's article
   are both silent (§5.4 item 6).
2. Does a `SharedArrayBuffer` posted to an `AudioWorkletNode` port at
   stream creation arrive without a glitch on an already running context,
   or must all streams share one worklet node created up front? Emscripten creates one worklet scope per context and
   forbids a second start (`libwebaudio.js:187`).
3. How expensive is `Atomics.notify` from the audio thread when a waiter
   exists? Emscripten tests that it works, not what it costs. Gate 3 should
   record worklet callback time with and without notifies.
4. Does the SDK module's memory actually grow in practice during a session
   (initial size against the 4 GiB maximum)? If it never does, option 2 of
   §2.3 is cheaper than it looks; if it does, a separate SAB is the only
   safe home.
5. On which clock does wasmer-gui publish time in the browser host, and
   from which thread's `performance` origin? The conversion in adopt item 5
   depends on it.
6. Is `renderQuantumSize` / `renderSizeHint` implemented in the browsers the
   design targets, or only reachable through Emscripten's fallback to 128?
   Not checked against browser release notes here.
7. What does Chrome do with a running `AudioContext` in a hidden tab that
   outputs only silence for more than 30 s (suspend, or keep the audio
   thread)? It decides whether the frame-count half of the snapshot keeps
   advancing for a muted stream.
8. JSPI in Safari and Firefox: status from a primary source (§6.1).
9. Should `Blocked` consume and discard, or hold (adopt item 8)? This is an
   ABI decision, not a measurement.
10. Emscripten's worklet growth handling has no automated test. If the
    design keeps any worklet-visible state in a growable memory, who tests
    growth during playback?
