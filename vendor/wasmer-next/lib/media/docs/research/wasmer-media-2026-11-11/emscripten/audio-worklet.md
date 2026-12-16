# Emscripten Wasm Audio Worklets: Wasm running on the audio thread

Research for `docs/plans/wasmer-media.md`, 2026-11-11. Nothing was built or
run. Every claim is tagged **[V]** (read in the source or an official
document named beside it) or **[I]** (inferred).

**Path prefixes used in citations**

| Prefix | Meaning |
|---|---|
| `EM/` | `third_party/emsdk/upstream/emscripten/` (version `"6.0.0"`, `EM/emscripten-version.txt:1`) |
| `SDK/` | `third_party/wasmer-sdk-upstream/` |
| `WX/` | `third_party/wasmer-pin-7096/lib/` (wasmer-wasix `0.705.0`, `WX/wasix/Cargo.toml:3`; the SDK pins the same version, `SDK/js/bindgen/Cargo.toml:38`) |
| `DESIGN` | `docs/plans/wasmer-media.md` |
| `DOC-AW` | `https://raw.githubusercontent.com/emscripten-core/emscripten/main/site/source/docs/api_reference/wasm_audio_worklets.rst` (line numbers of the copy fetched 2026-11-11) |
| `DOC-WW` | `https://raw.githubusercontent.com/emscripten-core/emscripten/main/site/source/docs/api_reference/wasm_workers.rst` (same) |
| `SDL3` | `https://raw.githubusercontent.com/libsdl-org/SDL/release-3.4.2/src/audio/emscripten/SDL_emscriptenaudio.c` (the SDL version Emscripten 6.0.0's port pins, `EM/tools/ports/sdl3.py:12-13`) |
| `WA` | `https://webaudio.github.io/web-audio-api/` (Editor's Draft, fetched 2026-11-11) |
| `HTML` | `https://html.spec.whatwg.org/multipage/webappapis.html` (fetched 2026-11-11) |

The emsdk checkout has no `site/` directory (`ls EM/` shows `docs`, `src`,
`system`, `test`, `tools`, no `site`) [V], so the two documentation pages were
read from the upstream `main` branch. They may be slightly newer than 6.0.0.

## 0. Answer in one page

- **Emscripten does run compiled Wasm on the browser's audio rendering thread.**
  A second `WebAssembly.Instance` of the program's own module is created
  inside the `AudioWorkletGlobalScope`, importing the same shared
  `WebAssembly.Memory`, and the browser's `process()` calls a C function
  pointer in it once per render quantum. [V] §2
- **It works because of five conditions, all owned by the toolchain.** One
  module plus one JS glue file that can be loaded into any realm; imports that
  are plain local JavaScript; a thread with a caller-supplied stack that is
  entered and returns, with no entry function and no blocking; a libc whose
  futex spins instead of waiting there; and set-up calls made on the main
  browser thread. [V] §2-§4
- **None of the five holds for a WASIX guest under the Wasmer JS SDK today.**
  The guest's imports are Rust functions in a second Wasm module (the SDK
  runtime) that parks threads with `Atomics.wait`, and a WASIX thread is
  started by an export that runs to completion. [V] §8
- **The design's sentence is too strong as written but its decision stands.**
  "A Wasm guest cannot run on" the worklet thread is false in general. What
  is true: it cannot without a host-to-guest call, a guest-side library, and
  a syscall-free thread kind that WASIX does not have, and a media player
  would still put a ring between its decoder and that callback. §8-§9
- **Emscripten's own mature consumers do not use it.** SDL3 3.4.2 (the port
  Emscripten ships) plays through a `ScriptProcessorNode` on the main thread;
  Emscripten's OpenAL and SDL1 schedule `AudioBufferSourceNode`s; every
  caller of the worklet API inside the Emscripten tree is a test. [V] §5
- **The worklet API gives a program no clock.** No `currentFrame`,
  `currentTime`, `outputLatency` or `getOutputTimestamp` in the C header.
  The worklet scope has no `performance.now()`. [V] §7

## 1. The API and the order of calls

All of it is in `EM/system/include/emscripten/webaudio.h` (205 lines) and
`EM/src/lib/libwebaudio.js` (474 lines).

### 1.1 Build flags

| Flag | Effect | Source |
|---|---|---|
| `-sAUDIO_WORKLET` | Enables the API; adds `worklet` to `ENVIRONMENT` | [V] `EM/src/settings.js:1591-1599`, `EM/tools/link.py:186-187` |
| `-sWASM_WORKERS` | Required: `#error "Building with -sAUDIO_WORKLET also requires enabling -sWASM_WORKERS"` | [V] `EM/src/lib/libwebaudio.js:1-3` |
| `-sAUDIO_WORKLET_SUPPORT_AUDIO_PARAMS` (default true) | AudioParam marshalling | [V] `EM/src/settings.js:1601-1606` |
| `-sWEBAUDIO_DEBUG` | Logging | [V] `EM/src/settings.js:1608-1610` |
| `-pthread` (optional) | "Hybrid mode": the worklet also gets a `struct pthread` | [V] `DOC-AW:26-28`, `EM/system/lib/wasm_worker/audio_worklet.c:17-21` |

### 1.2 Functions

| Function | What it does in JS | Source |
|---|---|---|
| `emscripten_create_audio_context(const EmscriptenWebAudioCreateAttributes*)` | `new AudioContext({latencyHint, sampleRate, renderSizeHint})`; returns an integer handle into a per-realm table `emAudio` | [V] `webaudio.h:35-43`, `libwebaudio.js:89-120` |
| `emscripten_start_wasm_audio_worklet_thread_async(ctx, stackLowestAddress, stackSize, cb, ud)` | `audioWorklet.addModule(<the program's own JS file>)`, then posts the module, the memory and the stack to the worklet scope | [V] `webaudio.h:76-84`, `libwebaudio.js:173-271` |
| `emscripten_create_wasm_audio_worklet_processor_async(ctx, {name, numAudioParams, audioParamDescriptors}, cb, ud)` | Posts `{_wpn: name, audioParams, ...}`; the worklet calls `registerProcessor(name, ...)` and posts back | [V] `webaudio.h:98-110`, `libwebaudio.js:283-327`, `EM/src/audio_worklet.js:314-336` |
| `emscripten_create_wasm_audio_worklet_node(ctx, name, options, processCallback, ud)` | Synchronous `new AudioWorkletNode(ctx, name, {..., processorOptions: {callback, userData, samplesPerChannel}})`; returns a handle | [V] `webaudio.h:152-172`, `libwebaudio.js:329-363` |
| `emscripten_audio_node_connect(src, dst, outIdx, inIdx)` | `srcNode.connect(dstNode.destination \|\| dstNode, ...)` | [V] `libwebaudio.js:381-392` |
| `emscripten_resume_audio_context_async(ctx, cb, ud)` | `ctx.resume().then(() => cb(1)).catch(() => cb(0))` | [V] `libwebaudio.js:122-133` |
| `emscripten_resume_audio_context_sync(ctx)` | `ctx.resume()`, result ignored | [V] `libwebaudio.js:135-140` |
| `emscripten_audio_context_state(ctx)` | `['suspended','running','closed','interrupted'].indexOf(ctx.state)` | [V] `libwebaudio.js:142-147`, `webaudio.h:45-49` |
| `emscripten_audio_context_quantum_size(ctx)` | `ctx.renderQuantumSize \|\| 128` | [V] `libwebaudio.js:79-81,366-372` |
| `emscripten_audio_context_sample_rate(ctx)` | `ctx.sampleRate` | [V] `libwebaudio.js:374-379` |
| `emscripten_audio_worklet_post_function_{v,vi,vii,viii,vd,vdd,vddd,sig}(id, fn, ...)` | `port.postMessage({_wsc: funcPtr, args})`; `id == 0` (`EMSCRIPTEN_AUDIO_MAIN_THREAD`) means worklet to main | [V] `webaudio.h:183-201`, `libwebaudio.js:394-464` |
| `emscripten_current_thread_is_audio_worklet()` | `() => ENVIRONMENT_IS_AUDIO_WORKLET`; a Wasm-to-JS call, "avoid calling it in hot paths" | [V] `libwebaudio.js:406`, `webaudio.h:178-181` |
| `emscripten_destroy_audio_context`, `emscripten_destroy_web_audio_node` | `suspend()` + drop the handle; `disconnect()` + drop | [V] `libwebaudio.js:149-165` |

### 1.3 The callback

```c
typedef struct AudioSampleFrame {
    const int numberOfChannels;
    const int samplesPerChannel;
    float *data;   /* planar: data[channelIndex*samplesPerChannel+i] */
} AudioSampleFrame;

typedef struct AudioParamFrame { int length; float *data; } AudioParamFrame;

typedef bool (*EmscriptenWorkletNodeProcessCallback)(
    int numInputs, const AudioSampleFrame *inputs,
    int numOutputs, AudioSampleFrame *outputs,
    int numParams, const AudioParamFrame *params, void *userData4);
```
[V] `EM/system/include/emscripten/webaudio.h:119-139`

- `sizeof(AudioSampleFrame)` is 12 on wasm32 (`numberOfChannels` 0,
  `samplesPerChannel` 4, `data` 8). [V] `EM/src/struct_info_generated.json:515-520`
- Samples are f32, planar, `samplesPerChannel` per channel. [V] `webaudio.h:125-127`
- `AudioParamFrame.length` is 1 or the quantum size. [V] `webaudio.h:132-134`
- Returning `false` stops the processor. The JS returns `!!didProduceAudio`
  because "Returning 1 or any other truthy value won't work in Chrome". [V]
  `EM/src/audio_worklet.js:250-252`
- The callback receives **no time, no frame counter and no latency**. [V]
  (the signature above is the whole of it)

### 1.4 Quantum and sample rate

- "always 128 in the 1.0 Web Audio API, though with the 1.1 API
  `emscripten_create_audio_context()` accepts a `renderSizeHint` option". [V]
  `DOC-AW:56-59`
- `renderSizeHint` is `AUDIO_CONTEXT_RENDER_SIZE_DEFAULT` (0, 128 frames),
  `AUDIO_CONTEXT_RENDER_SIZE_HARDWARE` (-1), or a frame count. [V]
  `webaudio.h:30-40`, `libwebaudio.js:98-107`
- The size is read once on the main thread and passed to the processor in
  `processorOptions.samplesPerChannel`, "fixed for the lifetime of the
  context". [V] `libwebaudio.js:351-355`, `audio_worklet.js:38-43`
- 128 frames is 2.67 ms at 48 kHz (arithmetic).

### 1.5 Order of calls

From the sample's own comment block [V] `EM/test/webaudio/audioworklet.c:8-25`
and `DOC-AW:80-177`:

1. `emscripten_create_audio_context()` on the main thread.
2. `emscripten_start_wasm_audio_worklet_thread_async()`, once per context:
   "This needs to be called exactly once during page's lifetime. There is no
   mechanism in Web Audio to shut down/uninitialize the scope."
3. In its callback: `emscripten_create_wasm_audio_worklet_processor_async()`.
4. In that callback: `emscripten_create_wasm_audio_worklet_node()`, then
   `emscripten_audio_node_connect(node, context, 0, 0)`.
5. On a user gesture: `emscripten_resume_audio_context_sync()`.

One context has one worklet thread and all its nodes share it: "Each Web
Audio context will utilize only a single audio processing thread." [V]
`DOC-AW:61-66`, `webaudio.h:78-79`

## 2. How compiled Wasm gets into the AudioWorkletGlobalScope

### 2.1 What is loaded

`audioWorklet.addModule({{{ wasmWorkerJs }}})` loads **the program's own
main JS file** into the worklet scope. [V] `EM/src/lib/libwebaudio.js:219`;
`wasmWorkerJs` is `locateFile('${TARGET_JS_NAME}')`, `EM/src/lib/libwasm_worker.js:30-40`.
Since 4.0.8 there is no separate `.aw.js` file. [V] `EM/ChangeLog.md:492-495`

In that scope the same file detects where it is:

```js
var ENVIRONMENT_IS_AUDIO_WORKLET = !!globalThis.AudioWorkletGlobalScope;
// Audio worklets behave as wasm workers.
if (ENVIRONMENT_IS_AUDIO_WORKLET) ENVIRONMENT_IS_WASM_WORKER = true;
```
[V] `EM/src/shell.js:56-61`

### 2.2 How the module and the memory arrive

The worklet scope has no global `onmessage` or `postMessage`:

> "AudioWorkletGlobalScope does not have a onmessage/postMessage()
> functionality at the global scope ... we cannot postMessage() information
> into it like one would do with Web Workers. Instead, we must create an
> AudioWorkletProcessor class, then instantiate a Web Audio graph node from
> it on the main thread. Using its message port and the node constructor's
> "processorOptions" field, we can share the necessary bootstrap information"

[V] `EM/src/audio_worklet.js:5-13`

The bootstrap message carries the compiled module and the shared memory as
objects (structured clone), not bytes:

```js
audioWorklet.port.postMessage({
  '_boot': 1,
  wwID,
  wasm: wasmModule,
  wasmMemory,
  stackLowestAddress, // sb = stack base
  stackSize,          // sz = stack size
#if PTHREADS
  pthreadPtr,
#endif
});
```
[V] `EM/src/lib/libwebaudio.js:249-267`

Two transports exist for that message:

| Browser | Transport | Source |
|---|---|---|
| Has `AudioWorklet.port` (Firefox 138 and later) | `audioWorklet.port.postMessage(msg)` to the global `port` | [V] `libwebaudio.js:224-231`, `audio_worklet.js:258-268,302` |
| Lacks it (Chrome and Safari as of this source; tickets `crbug.com/446920095`, `webkit.org/b/299386`) | A dummy processor `em-bootstrap` is registered; the main thread creates `new AudioWorkletNode(ctx, 'em-bootstrap', {processorOptions: msg})`, so the boot message travels in **`processorOptions`** and later messages use that node's `port` | [V] `libwebaudio.js:231-246`, `audio_worklet.js:273-299` |

### 2.3 What bootstraps the instance

`startWasmWorker(props)` sets `wasmMemory = props.wasmMemory`, calls
`updateMemoryViews()`, sets `wasmModule = props.wasm`, then `createWasm();
run();`. [V] `EM/src/wasm_worker.js:9-32`

In a worker-like realm `createWasm` instantiates **synchronously**, on the
audio thread:

```js
var instance = new WebAssembly.Instance(wasmModule, getWasmImports());
```
[V] `EM/src/preamble.js:862-871`

The imports are the JS glue's own functions, re-created in the worklet realm
because the whole glue file was loaded there. [I] (follows from 2.1)

The memory is imported, never created by the module: `if settings.PTHREADS or
settings.WASM_WORKERS: settings.IMPORTED_MEMORY = 1`. [V] `EM/tools/link.py:1576-1577`

### 2.4 Stack and TLS

The caller supplies the stack region. `initRuntime` in a Wasm Worker realm
calls `_wasmWorkerInitializeRuntime()` ([V] `EM/src/preamble.js:142-143`),
which calls the Wasm export
`_emscripten_wasm_worker_initialize(wwID, stackLowestAddress, stackSize)`
([V] `EM/src/lib/libwasm_worker.js:126-127`). That function, in assembly:

1. `global.set __self_id` (the worker id).
2. `stack_end = stackLowestAddress + (__tls_size + 15) & -16`;
   `stack_base = stackLowestAddress + stackSize`;
   `emscripten_stack_set_limits(stack_base, stack_end)`.
3. `__wasm_init_tls(stackLowestAddress)`: the TLS block is the **bottom of
   the supplied stack region**.
4. `global.set __stack_pointer` to `stack_base`, after TLS init because
   "`__wasm_init_tls` ... destroys the value it was set to".

[V] `EM/system/lib/wasm_worker/wasm_worker_initialize.S:29-83`

In hybrid mode the region also holds the thread descriptor: "`[ struct
pthread ] [ pthread TSD slots ] [ ... stack ] [ TLS data ]`", filled in by
`_emscripten_init_pthread`, which links the new descriptor into the thread
list. [V] `EM/system/lib/wasm_worker/library_wasm_worker.c:87-155`,
`EM/system/lib/wasm_worker/audio_worklet.c:15-26`. It costs about 500 bytes.
[V] `EM/ChangeLog.md:85-88`

The examples use a 4096-byte static array. [V] `EM/test/webaudio/audioworklet.c:164`,
`DOC-AW:94`. The stack must be 16-byte aligned and a multiple of 16. [V]
`webaudio.h:80-81`, `libwebaudio.js:183-186`

So this "thread" has no entry function. It is initialised once, returns to
the browser, and is re-entered by the browser for each quantum. The TLS
separation is tested: [V] `EM/test/webaudio/audioworklet.c:31-34,60-65,101-112`.

### 2.5 How `process()` calls Wasm and how samples move

The processor class is `WasmAudioWorkletProcessor`. Its constructor resolves
the C function pointer to a JS-callable Wasm function once:
`this.callback = {{{ makeDynCall('iipipipp', 'opts.callback') }}}`. [V]
`EM/src/audio_worklet.js:26-37`. The pointer is a table index; it is valid in
the worklet's instance because both instances come from the same module. [I]

Per quantum, `process(inputList, outputList, parameters)` does this [V]
`EM/src/audio_worklet.js:97-253`:

1. Under `ALLOW_MEMORY_GROWTH`, refresh the output views if the heap buffer
   changed (§3.3). Lines 103-109.
2. Compute sizes, then `stackAlloc` one block on **the worklet's Wasm stack**
   for all structs and all sample data. Lines 119-156.
3. For each input: write an `AudioSampleFrame`, then
   `HEAPF32.set(channel, ...)` per channel. **One copy in per input
   channel.** Lines 165-177.
4. For each AudioParam: write an `AudioParamFrame` and copy its array. Lines
   179-191.
5. For each output: write an `AudioSampleFrame` pointing at stack space.
   Lines 200-209.
6. `this.callback(numInputs, inputsPtr, numOutputs, outputsPtr, numParams,
   paramsPtr, this.userData)`. Line 235.
7. If it returned true: `subentry.set(this.outputViews[--outputViewsNeeded])`
   per output channel. **One copy out per output channel.** Lines 236-246.
8. `stackRestore`. Line 248.

The output views are created once, as `HEAPF32.subarray` over fixed addresses
at the top of the worklet stack, at most
`min((stackSize - 16) / bytesPerChannel, 64)` of them. [V]
`EM/src/audio_worklet.js:46-51,69-81`

**Cost per quantum** for stereo out, no inputs, no params: one 12-byte
struct, 1024 bytes of stack for data, one Wasm call, two 512-byte typed-array
copies. At 48 kHz that is 375 calls and about 384 KB copied a second
(arithmetic from the above). The copies exist because the Web Audio output
arrays are not in Wasm memory. [I]

Two details a re-implementer would trip over:

- **The output block is not cleared.** It is stack memory. A callback that
  returns true without writing emits whatever was there: "for muted we need
  to fill the buffer with zeroes otherwise it repeats the last frame". [V]
  `EM/test/webaudio/audioworklet_params_mixing.c:65-66`
- The documentation claims the runtime "has been carefully developed to
  guarantee that no temporary JavaScript level VM garbage will be generated".
  [V] `DOC-AW:20-24`

## 3. Restrictions on code that runs in the worklet

### 3.1 Table

| Restriction | What actually happens | Source |
|---|---|---|
| **No `Atomics.wait`** | Worklet agents cannot block: "Only shared and dedicated worker agents allow the use of JavaScript Atomics APIs to potentially block." | [V] `HTML` (agent creation), [V] `EM/system/include/emscripten/atomic.h:203-206`: "cannot be used on the main browser thread, or in Audio Worklets" |
| `emscripten_futex_wait` | **Spins.** "For the main browser thread and audio worklets we can't use `__builtin_wasm_memory_atomic_wait32` so we have busy wait instead." The thread is marked with `supports_wait = !ENVIRONMENT_IS_AUDIO_WORKLET`. | [V] `EM/system/lib/pthread/emscripten_futex_wait.c:160-164`, `EM/src/lib/libwasm_worker.js:29,131,363`, `EM/system/lib/pthread/emscripten_thread_state.S:91-99` |
| `emscripten_lock_wait_acquire`, `emscripten_lock_waitinf_acquire`, `emscripten_semaphore_wait*`, `emscripten_condvar_wait*` | Call `emscripten_atomic_wait_u32` directly, the raw instruction, so they are unusable there | [V] `EM/system/lib/pthread/emscripten_thread_primitives.c:18-39,88-119,131-149`; that the instruction traps rather than returns in a non-blocking agent is [I] |
| `emscripten_lock_busyspin_wait_acquire`, `emscripten_lock_try_acquire`, `emscripten_lock_release` | Work; the worklet lock test spins for up to 1000 ms inside the callback | [V] `EM/test/webaudio/audioworklet_emscripten_locks.c:5-11,84-95`, `emscripten_thread_primitives.c:41-72` |
| `pthread_mutex_*`, `pthread_cond_*`, `pthread_self`, TSD | Only in hybrid mode (`-sWASM_WORKERS -pthread`). A contended mutex reaches `emscripten_futex_wait` and therefore spins. | [V] `DOC-WW:179-196`, `EM/system/lib/libc/musl/src/thread/__wait.c:18`, `EM/system/lib/libc/musl/src/thread/__timedwait.c:60` |
| `pthread_create`, `pthread_join`, `pthread_detach`, `pthread_cancel` | "still not supported for Wasm Workers, even in hybrid mode" | [V] `DOC-WW:194-196` |
| Without `-pthread` | "All pthread functions are now undefined when building with `-sWASM_WORKERS`" | [V] `EM/ChangeLog.md:125-128` |
| **`malloc`** | Allowed, not real-time safe. The memory-growth test calls `malloc` on the worklet thread. The allocator lock is a spin lock without pthreads and a `pthread_mutex` (hence a futex spin) with them. | [V] `EM/test/webaudio/audioworklet_memory_growth.c:56-64,73-76`, `EM/system/lib/dlmalloc.c:23-30`, `EM/system/lib/emmalloc.c:127-131` |
| Proxied calls, file system | Wasm Workers have no proxy queue: "Wasm Workers do not provide this functionality." No built-in way to reach MEMFS state held by another thread. | [V] `DOC-WW:214-225`; the consequence for files is [I] |
| `postMessage`, `addEventListener` at global scope | Absent. "Audio Worklets do not have postMessage()ing capabilities." Messages go through the processor `port`. | [V] `EM/src/lib/libwasm_worker.js:150-166,176-185` |
| `TextDecoder` | "In Audio Worklets TextDecoder API is intentionally not exposed". `-sTEXTDECODER=2` gives a link warning: "Text decoding will be unavailable in Audio Worklets." | [V] `EM/tools/link.py:1185-1190`, `EM/src/lib/libwebaudio.js:4-6`, `EM/src/lib/libstrings.js:12-18` |
| `performance.now()` | "AudioWorkletGlobalScope does not have performance.now()". `emscripten_get_now` falls back to `Date.now`: millisecond resolution, not monotonic. | [V] `EM/src/lib/libcore.js:1374-1389,1398-1409,1417-1419` |
| `setTimeout`, `clearTimeout` | Not in the scope: "simply aliasing `clearTimeout` would cause the module to fail to load in the audio worklet context" | [V] `EM/src/lib/libeventloop.js:127-131` |
| `fetch` | "Audio Worklets do not have any kind of fetch API" | [V] `DOC-AW:33-36`, `EM/ChangeLog.md:217-223` |
| `crypto.getRandomValues` | Absent; `getentropy` returns an error | [V] `EM/src/lib/libwasi.js:590-594`, `EM/test/webaudio/audioworklet.c:67-71` |
| Dynamic `import()` | Rejected in any worklet: "If settingsObject's global object implements WorkletGlobalScope or ServiceWorkerGlobalScope and loadState is undefined ... ThrowCompletion(a new TypeError)" | [V] `HTML` (HostLoadImportedModule) |
| Custom loops | "spinning a custom `for(;;)` loop is not possible"; the callback "should execute as quickly as possible and be non-blocking" | [V] `DOC-AW:68-72` |
| Stack | Fixed, caller-supplied, shared with the per-quantum sample data; at most 64 output channel views | [V] `EM/src/audio_worklet.js:46-54,157-160` |
| Exceptions and traps | Nothing in Emscripten catches them around the callback (line 235 is a bare call). Per the specification an unhandled exception fires `processorerror` and "the processor will output silence throughout its lifetime". | [V] `EM/src/audio_worklet.js:235`, [V] `WA` (`onprocessorerror`) |
| Teardown | None: "There is no mechanism in Web Audio to shut down/uninitialize the scope." | [V] `EM/test/webaudio/audioworklet.c:16-17` |
| Sanitizers, dynamic linking, `-sSINGLE_FILE`, `WASM_ESM_INTEGRATION` | Link errors with `WASM_WORKERS` | [V] `EM/tools/link.py:665-666,963-964`, `EM/tools/settings.py:129`, `EM/src/lib/libwebaudio.js:7-9`, `EM/src/lib/libwasm_worker.js:12-20` |

### 3.2 The futex spin is a second-class path

The spin loop used in the worklet is named `futex_wait_main_browser_thread`.
Its own comment says "Only the main browser thread is allowed to call into
this function. It is not thread-safe to be called from any other thread", it
asserts `emscripten_is_main_browser_thread()`, and it registers the waiter in
one global, `_emscripten_main_thread_futex`. [V]
`EM/system/lib/pthread/emscripten_futex_wait.c:32-58`,
`EM/system/lib/pthread/emscripten_futex_wake.c:17-19`. A worklet is not the
main browser thread (`is_main_thread=0`, `libwasm_worker.js:131`). So with
assertions on, a contended wait in the worklet trips an assert, and with them
off the main thread and the worklet can compete for the single slot. [I]
(read from the code; not run)

### 3.3 Memory growth with a shared memory

- In the worklet: "Recreate the output views if the heap has changed", by
  `if (HEAPF32.buffer != this.outputViews[0].buffer) this.createOutputViews();`,
  with "TODO: add support for GROWABLE_ARRAYBUFFERS". [V]
  `EM/src/audio_worklet.js:103-109`
- In all glue under shared memory with growth, every `HEAPxx` use is rewritten
  to `(growMemViews(), HEAPxx)`, and `growMemViews` compares
  `wasmMemory.buffer != HEAP8.buffer`. [V] `EM/src/runtime_common.js:15-24`,
  `EM/tools/acorn-optimizer.mjs:1081-1123`, `EM/tools/link.py:2289-2291`
- This is why the **`WebAssembly.Memory` object** is sent to the worklet and
  not a buffer: views must be re-derived from it. [V] `libwebaudio.js:261`
- Growing from the worklet thread itself is exercised by a test (space key
  posts `doGrow` to the worklet). [V]
  `EM/test/webaudio/audioworklet_memory_growth.c:66-80`
- Wasm code inside the callback is unaffected by growth elsewhere; only JS
  views are. [I]

### 3.4 Glitch and overrun

Emscripten has no handling and no reporting. `process()` runs for as long as
the C callback takes. [V] `EM/src/audio_worklet.js:97-253` (no timing code).
The header and documentation say only that the code must be fast. [V]
`DOC-AW:68-72`. The specification describes the result as an underrun that
"produces an audible "click"", and defines `AudioContext.playbackStats`
(`AudioPlaybackStats`) to count underruns. [V] `WA` (§1.33). Emscripten does
not expose it. [V] (no match for `playbackStats` in `libwebaudio.js`)

## 4. Pthreads, the main thread and browser requirements

- **A pthreads build can use it**, as a hybrid: "It is possible to also
  enable the `-pthread` option while targeting Audio Worklets, but the audio
  worklets will always run in a Wasm Worker, and not in a Pthread." [V]
  `DOC-AW:26-28`. Tested with `-pthread -sPTHREAD_POOL_SIZE=2`. [V]
  `EM/test/test_browser.py:5461-5465,5516`
- **`-sPROXY_TO_PTHREAD` is documented as unsupported with Wasm Workers.**
  [V] `DOC-WW:453-460`. The linker does not reject the combination: it is not
  in `INCOMPATIBLE_SETTINGS`. [V] `EM/tools/settings.py:126-150`
- **The API only works when called on the main browser thread, and nothing
  proxies it.** `libwebaudio.js` has zero `__proxy` annotations ([V] `grep -c
  __proxy EM/src/lib/libwebaudio.js` is 0; `libhtml5.js` has 63). It does
  `new AudioContext(opts)` in whatever realm calls it
  ([V] `libwebaudio.js:118`), and the handle table `emAudio` is a JS object of
  that realm ([V] `libwebaudio.js:12-13`). `AudioContext` is exposed to
  `Window` only (`prior-art-apis.md:483-485`). So a program whose `main()`
  runs in a pthread cannot call these functions from `main()`; it must run
  them on the main thread itself. [I] The sample asserts it:
  `assert(emscripten_is_main_browser_thread());`. [V]
  `EM/test/webaudio/audioworklet.c:167`
- Post functions are bound to the creating thread too: "the Audio Context
  denoted by the ID must have been created by the calling thread". [V]
  `webaudio.h:189`
- **Nauta's own Emscripten build used `-sPROXY_TO_PTHREAD`**
  (`CLAUDE.md:32`), so this API was
  outside its documented configuration. [I] Nauta's Emscripten-era audio was
  a push sink: "a private output port transfers it to an AudioContext sink
  ... uses bounded AudioBufferSourceNode scheduling", "schedules up to 180 ms
  ahead, retains at most 32 packets". [V]
  `docs/research/napi/wasm-media-source-2026-10-01/README.md:26-28,76-77`,
  `web/media-pcm-sink.js:9,15`
- **Browser requirements.** `SharedArrayBuffer` (hence COOP/COEP): the
  runtime checks `_emscripten_has_threading_support()`. [V]
  `EM/src/lib/libwasm_worker.js:187-192`. A secure context: without
  `audioContext.audioWorklet` the start callback gets `success = false`, with
  a hint about `http://`. [V] `EM/src/lib/libwebaudio.js:207-217`. Emscripten
  6.0.0's floor is Chrome 85, Firefox 79, Safari 14.1. [V]
  `EM/ChangeLog.md:32-37`. Which browser versions actually run a shared
  memory in a worklet was not checked. [I]

## 5. How programs feed it

### 5.1 Inside the Emscripten tree: synthesise or mix in the callback

Every caller of `emscripten_create_wasm_audio_worklet_node` in the tree is a
test under `EM/test/webaudio/`. [V] (grep over `EM/`, excluding
`node_modules`: 11 test files, the header, `audio_worklet.c`,
`libwebaudio.js`)

| Test | What the callback does | Source |
|---|---|---|
| `audioworklet.c` | `rand()` noise | [V] lines 73-78 |
| `audio_worklet_tone_generator.c` | Sine from two plain shared floats the main thread writes | [V] lines 14-22, 31-56, 136-143 |
| `audioworklet_in_out_*.c`, `audioworklet_2x_*.c`, `audioworklet_params_mixing.c`, `audioworklet_memory_growth.c` | Mix node **inputs** that come from `<audio>` elements through `createMediaElementSource`; the browser does the decoding | [V] `audioworklet_test_shared.inc:29-43`, `audioworklet_memory_growth.c:18-54` |
| `audioworklet_emscripten_locks.c` | Arithmetic under a spin lock | [V] lines 81-97, 106-128 |
| `audioworklet_worker.c` | A posted function wakes a Wasm Worker with `emscripten_futex_wake` | [V] lines 21-35 |

**No test or sample decodes in the worklet, and none drains a ring filled by
another thread.** [V] (the table is the full list). The documentation names
three ways to talk to the audio thread: AudioParams, "lock-free atomics
operations" on shared memory, and the post functions, the last "relatively
slow" with "a really high latency cost" and it "will generate garbage on the
JS heap". [V] `DOC-AW:186-209`, `webaudio.h:185-193`

### 5.2 Emscripten's audio libraries do not use it

| Library | Mechanism | Source |
|---|---|---|
| SDL3 3.4.2 (the shipped port) | `createScriptProcessor`, `onaudioprocess` on the main thread, samples copied in `MAIN_THREAD_EM_ASM` | [V] `SDL3:39-58,259-274`; "technically, this is just runs in idle time in the main thread", `SDL3:314-315` |
| SDL 1 (`libsdl.js`) | Timer-driven callback, `AudioBufferSourceNode`s scheduled at `nextPlayTime` against `audioContext.currentTime` | [V] `EM/src/lib/libsdl.js:2455,2484,2508,2532-2555` |
| OpenAL (`libopenal.js`) | Scheduled buffer sources against `audioCtx.currentTime` | [V] `EM/src/lib/libopenal.js:116-133,185-188,216-317` |
| miniaudio | `ScriptProcessorNode` by default; worklets need `-sAUDIO_WORKLET=1 -sWASM_WORKERS=1 -sASYNCIFY` | [V] in `prior-art-apis.md:543-545` (not re-read here) |

So after three and a half years (the feature arrived in 3.1.32, February
2023, [V] `EM/ChangeLog.md:1340,1352-1353`), the callback-on-the-audio-thread
path is what a program opts into for synthesis, not what the general-purpose
audio layers are built on. [I]

## 6. Autoplay

- A context starts suspended; the tutorial resumes it in a click handler
  because "audio playback can only be initiated as a response to user input".
  [V] `DOC-AW:118-120,146-157`
- State exposed: `emscripten_audio_context_state()` returns 0 suspended, 1
  running, 2 closed, 3 interrupted. [V] `webaudio.h:45-49`,
  `libwebaudio.js:142-147`
- `emscripten_resume_audio_context_async` reports 1 if `resume()` resolved, 0
  if it rejected. [V] `libwebaudio.js:122-133`
- The gesture must be handled on the main thread. Sending the input event to
  another thread first "prevents security sensitive operations, like
  fullscreen requests, pointer locking and audio playback resuming". [V]
  `DOC-WW:245-250`
- Emscripten's general helper, used by SDL1 and OpenAL, listens **once** for
  `keydown`, `mousedown`, `touchstart` on `document` and `#canvas` and calls
  `ctx.resume()` if suspended. [V] `EM/src/lib/libcore.js:1735-1743`
- SDL3 is more thorough. If `navigator.userActivation` exists it polls
  `navigator.userActivation.hasBeenActive` from a `setInterval` and calls
  `resume()`. While the context is suspended it keeps calling the
  application's audio callback at the real-time rate into a buffer that is
  thrown away, "so the app can make progress and/or avoid flooding audio
  queues until we can actually play audio". [V] `SDL3:163-167,276-294`

## 7. Clock

**The Wasm Audio Worklets API exposes no timing.** [V] A search of
`EM/src/lib/libwebaudio.js`, `EM/src/audio_worklet.js` and
`EM/system/include/emscripten/webaudio.h` for `currentFrame`, `currentTime`,
`outputLatency`, `baseLatency` and `getOutputTimestamp` finds nothing. The
only clock-related calls are `emscripten_audio_context_sample_rate` and
`emscripten_audio_context_quantum_size`.

What a program can reach with its own `EM_JS`:

| Where | Available | Source |
|---|---|---|
| In the worklet | The scope's globals `currentFrame` (unsigned 64-bit, "the current frame of the block of audio being processed"), `currentTime`, `sampleRate`, `renderQuantumSize`. Emscripten declares the first three for Closure only. | [V] `WA` §1.32.3.1, `EM/src/closure-externs/audio-worklet-externs.js:4-7` |
| In the worklet | A wall clock only: `Date.now()`. No `performance.now()`. | [V] `EM/src/lib/libcore.js:1374-1389` |
| On the main thread | `emscriptenGetAudioObject(ctx)` returns the real `AudioContext`, so `getOutputTimestamp()` (`contextTime`, and `performanceTime` "in the same units and origin as performance.now()"), `outputLatency`, `baseLatency` | [V] `EM/src/lib/libwebaudio.js:74-76`, `WA` (`getOutputTimestamp`) |
| Across threads | Each realm's `performance.now()` has its own origin; pthread builds use `performance.timeOrigin + performance.now()` to compare | [V] `EM/src/lib/libcore.js:1368-1372` |

Consequence for A/V sync: the audio thread can count frames exactly but
cannot say what time it is, and the thread that can relate context time to
`performance.now()` is the main thread. A program must combine the two. [I]

## 8. Could the same be done for a WASIX guest under the Wasmer JS SDK?

### 8.1 What Emscripten relies on, and what the SDK has instead

| Emscripten condition | Under the Wasmer JS SDK | Source |
|---|---|---|
| One Wasm module; imports are JS functions that exist in every realm that loads the glue | Two Wasm modules per thread. The SDK runtime is itself Wasm (wasm-bindgen) on its own shared memory; each worker does `const sdk = await import(sdkUrl); const exports = await sdk.default({ module_or_path: module, memory });`. The guest's WASIX imports are Rust functions in that runtime. | [V] `SDK/js/bindgen/src-js/worker.js:29-38`, `SDK/js/bindgen/Cargo.toml:35-38`, `SDK/js/bindgen/src/tasks/task_wasm.rs:86-95` |
| Glue loads with `addModule`, static script | Worker bootstrap uses dynamic `import()` (rejected in worklets, §3.1), `globalThis.onmessage`, `globalThis.postMessage`, `globalThis.close()` (absent in worklets) | [V] `worker.js:8,25-26,31` |
| No `TextDecoder` needed | The SDK's worker code uses `new TextDecoder()`; wasm-bindgen glue normally constructs one at load. | [V] `SDK/js/src/browser-worker.ts:281-283`; the wasm-bindgen part is [I] (generated glue is not in the checkout) |
| Blocking primitives spin on that thread | The runtime blocks by parking: `block_on` loops on `parker.park()`. `futex_wait` and `thread_sleep` go through `__asyncify_with_deep_sleep`, which ends in `block_on(work)`. Rust `Mutex::lock` "uses Atomics.wait under wasm", which the SDK already has to avoid on the main thread. The network bridge calls `Atomics.wait(control, 0, 0)` directly. | [V] `WX/virtual-io/src/waker.rs:5-22`, `WX/wasix/src/syscalls/mod.rs:512-600`, `WX/wasix/src/syscalls/wasix/futex_wait.rs:17,165`, `SDK/js/bindgen/src/node_network.rs:142-144`, `SDK/js/src/browser-worker.ts:256` |
| Allocator lock can be spun on briefly | The SDK's global allocator lock "is a bare spin lock with no owner tracking"; a holder that stops leaves every other thread spinning "forever on its next allocation" | [V] `SDK/js/bindgen/src/tasks/worker_gate.rs:3-8` |
| Thread = "initialise stack and TLS, return, be re-entered" (`_emscripten_wasm_worker_initialize`) | Thread = a new instance of the guest module on the attached shared memory, started by calling the guest export `wasi_thread_start(tid, start_arg)`, which runs the thread to its end. Stack and TLS come from the guest's `ThreadStart { stack_upper, stack_size, guard_size, tls_base }`. | [V] `WX/wasix/src/syscalls/wasix/thread_spawn.rs:66-82,122,207-212,222-227`, `:254-273`; `task_wasm.rs:59-68` |
| Set-up on the main thread, where the program's `main()` runs | The guest runs in a Worker and may sit in `Atomics.wait`; the page side belongs to the host | [V] `DESIGN:931-935` |

### 8.2 Two ways it could be attempted

**(A) A full WASIX thread in the worklet.** Needs the SDK runtime module
instantiated in the `AudioWorkletGlobalScope`, with a wasm-bindgen thread
(its own TLS and stack in SDK memory), a worklet-safe bootstrap, and every
lock and wait in `wasmer-wasix` that the thread could touch made
non-blocking. Each WASIX syscall begins by taking runtime locks (for example
`self.state.futexs.lock()`, `futex_wait.rs:17`). One contended lock on that
thread throws. This is a port of the runtime, not a feature. [I]

**(B) A bare guest instance in the worklet.** `new
WebAssembly.Instance(guestModule, stubs)` with the guest's shared memory and
with every import (WASIX, wasmer-media, gui, webgpu, napi) replaced by a
stub that fails. Mechanically this is what Emscripten does, and the
transport is proven: a `WebAssembly.Module` and a shared `WebAssembly.Memory`
can be handed to a worklet through `processorOptions` (§2.2). It would need:

1. A host-to-guest call per quantum. The design forbids callbacks
   (`DESIGN:168`, `DESIGN:185`).
2. A guest-side library. The guest must export something like "initialise
   this stack and TLS, then return" plus the render entry, because
   `wasi_thread_start` does not return until the thread ends. The design has
   "No guest library" (`DESIGN:177-178`).
3. A new kind of guest thread that the WASIX runtime does not know: no tid,
   no signals, no `thread_exit`, invisible to the process's thread list. [I]
4. Guest code on that thread that calls nothing. What it may legally do:
   compute, read and write shared memory, use atomic load, store,
   compare-exchange and notify. What it may not: any syscall (clock, log,
   futex), a contended libc lock (wasix-libc reaches the `futex_wait` import,
   which would be a stub), `malloc` unless its lock is free, anything that
   can trap. [I]
5. A second instance of a very large module created synchronously on the
   audio thread (Emscripten does it that way, `EM/src/preamble.js:869`). For
   a guest the size of a browser engine the instantiation stall and the
   per-instance tables are unmeasured. [I]
6. Guests that link dynamically are spawned with
   `SpawnType::NewLinkerInstanceGroup`, not a plain second instance
   (`thread_spawn.rs:214-221`); a bare instance would not have their tables.
   [V for the spawn type; I for the consequence]

### 8.3 Would it be better than the host-drained ring? Both sides

**For running the guest's callback in the worklet**

- **Latency.** Nothing is buffered beyond one quantum (2.67 ms at 48 kHz). A
  ring adds its fill level. That matters for instruments, games and a guest
  that implements Web Audio itself (WebCore's `AudioContext` is a pull graph;
  Nauta currently exposes none, `src/napi/bindings/LegacyBindings.cpp:342`).
- **Exact position.** The callback could read `currentFrame` for the block it
  is filling, with no interpolation between snapshots.
- **No pump thread.** No guest thread to wake, no wake latency, no ring
  sizing decision.
- **Callback-style programs port directly.** SDL-, miniaudio- and
  PortAudio-shaped code expects a pull callback.
- **It is demonstrably possible in a browser**, which the design's sentence
  denies.

**Against**

- **It breaks two house rules at once** (no callbacks, no guest library) and
  needs a third thing the runtime lacks (a syscall-free thread kind). §8.2
- **For media playback it buys nothing.** A player decodes on another thread;
  the callback could only copy from a ring the guest wrote itself. That is
  the host-drained ring with the copy moved from trivial host JS into guest
  Wasm. Emscripten's own samples never do it, and its libraries stay off the
  worklet (§5). The design's bar is "YouTube- and TikTok-class playback"
  (`DESIGN:13`), where latency is irrelevant because sync is by clock.
- **It does not help the stall problem.** The design's worry is a guest main
  thread stalled for 0.44 to 0.99 s (`DESIGN:738-744`). A callback fed by a
  stalled guest thread starves the same way.
- **The audio thread becomes guest-controlled.** A loop or a long computation
  in the callback stalls every node on the context, and the scope cannot be
  torn down (§3.1). A trap silences the node for good, and a trap while
  holding a guest lock in shared memory strands other guest threads. With a
  host drain, the worst a guest can do is underrun its own stream. [I]
- **The clock is still not available there.** No `performance.now()` in the
  worklet (§7), so "host time" must come from the page thread either way.
- **It is browser-only in practice.** The same ABI on a native host would
  have a CoreAudio or WASAPI real-time thread call a guest export; the
  headless reference host would have to imitate that. [I]
- **Even Emscripten restricts it hard:** main-thread set-up only, no
  `PROXY_TO_PTHREAD`, no dynamic linking, hand-sized stack, spin on
  contention (§3, §4).

**Assessment.** For the stated goal the host-drained ring is the better
design, and the reasons are structural, not "Wasm cannot run there". A pull
tier is possible later as a separate, optional module for low-latency
synthesis, at the cost in §8.2 (B). Nothing in the v0 push ABI prevents
adding it, since "The module only grows" (`DESIGN:189`). [I]

## What this confirms in the wasmer-media design

1. **Push into a ring that a worklet drains is the workable browser shape.**
   Emscripten's documentation lists shared memory with lock-free atomics as
   the way to feed the audio thread and calls messaging slow and
   garbage-producing. [V] `DOC-AW:186-209`, `webaudio.h:185-193`
2. **A `SharedArrayBuffer`-backed `WebAssembly.Memory` reaches the worklet.**
   Emscripten ships exactly this, through `processorOptions` or a port. [V]
   `EM/src/lib/libwebaudio.js:231-267`. This supports `DESIGN:955-957`.
3. **The page half must be on the page thread.** `AudioContext`, node
   creation, `resume()` and the gesture are main-thread only in Emscripten
   too, with no proxying. [V] §4, `DOC-WW:245-250`. This supports
   `DESIGN:931` and `DESIGN:734-735`.
4. **Autoplay blocking is a state the program must see.** Emscripten exposes
   suspended, running, closed and interrupted. SDL3 treats suspended as a
   normal condition and keeps the application's clock moving. [V] §6. This
   supports `Blocked` and `Interrupted` in `DESIGN:356` and `DESIGN:731-736`.
5. **Nothing may block on the audio thread, and a callback there forbids
   syscalls, waits and safe allocation.** [V] §3. This is the substance
   behind the rejection at `DESIGN:169`.
6. **The pump belongs off the main thread.** SDL3's main-thread
   `ScriptProcessorNode` is the cautionary case. [V] `SDL3:259-274,314-315`.
   This supports `DESIGN:740-741`.
7. **The quantum is not a constant.** `renderQuantumSize || 128` and
   `renderSizeHint` exist. [V] `libwebaudio.js:79-81,98-107`. This supports
   reporting `bufferFrames` rather than assuming 128 (`DESIGN:358`).
8. **Emscripten offers no audio clock at all**, so the design's position
   snapshot is an addition over this prior art, not a duplicate. [V] §7

## What this contradicts or weakens

1. **[V]** Design sentence: "A pull audio callback | CoreAudio and
   AudioWorklet pull on real-time threads a Wasm guest cannot run on"
   (`DESIGN:169`).
   Finding: Emscripten has run program Wasm on the AudioWorklet thread since
   3.1.32 by instantiating the module a second time in the worklet scope on
   the shared memory (`EM/src/preamble.js:869`,
   `EM/src/audio_worklet.js:235`). The rejection holds for other reasons:
   it needs a host-to-guest call, a guest library, a thread that makes no
   syscall and never waits, and the SDK runtime's imports cannot run there
   (§8). The sentence should give those reasons.
2. **[I]** Design sentence: "**The clock is one snapshot.** `GetPosition`
   returns how many of the guest's frames have been *heard*, the host time at
   which that was true, and the latency." (`DESIGN:718-720`), with "The
   host's real-time callback (CoreAudio, WASAPI, an AudioWorklet) drains the
   ring." (`DESIGN:714-716`).
   Finding: in a browser the draining callback cannot read a monotonic clock
   ("AudioWorkletGlobalScope does not have performance.now()",
   `EM/src/lib/libcore.js:1374-1377`). It knows frames (`currentFrame`); only
   the page thread knows time (`getOutputTimestamp`). The snapshot is
   therefore assembled from two threads, and its time half goes stale when
   the page thread is busy. `DESIGN:955-956` already names a "page half"; the
   text of §7 reads as if one callback produced the whole record.
3. **[I]** Design sentence: "`hostTime` is converted into the guest's clock
   when the snapshot is taken" (`DESIGN:723`).
   Finding: page, worker and worklet do not share a `performance.now()`
   origin; Emscripten adds `performance.timeOrigin` for cross-thread
   comparison (`EM/src/lib/libcore.js:1368-1372`). The conversion needs that
   term stated, or a page-published offset.
4. **[I]** Design sentence: "shared memory | tables, the event queue, chunk
   and PCM rings (Rust, inside the SDK module, as wasmer-gui does)"
   (`DESIGN:938-939`).
   Finding: a ring inside a growable shared linear memory is only reachable
   from the worklet through views that must be re-derived after growth;
   Emscripten sends the `WebAssembly.Memory` object and checks the buffer
   identity every quantum (`EM/src/audio_worklet.js:103-109`,
   `libwebaudio.js:261`). The design does not say what the worklet is given.
   A ring whose address lies above the buffer length the worklet captured is
   out of its reach.
5. **[I]** Design sentence: "The page half resumes the context inside every
   activation event (keydown, mousedown, pointerup, touchend)."
   (`DESIGN:734-735`).
   Finding: not wrong, but SDL3 also resumes without a new event when
   `navigator.userActivation.hasBeenActive` is already true
   (`SDL3:280-284`). A stream started after the user has interacted would
   otherwise wait for the next gesture.
6. **[I]** Design sentence: "`Start` can leave the stream blocked and
   `play()` can reject, while the guest runs its clock from monotonic time"
   (`DESIGN:732-734`).
   Finding: the design says what the clock does while blocked but not what
   the ring does. SDL3 keeps consuming at real-time rate and discards
   (`SDL3:276-294`). A ring that simply fills gives `Write` nothing to accept
   and no `AudioOutputWritable`, which a guest pump must not mistake for a
   stall.

## What the design should adopt

1. **Reword the rejection row** (`DESIGN:169`) to the real reasons: it needs
   the host to call the guest; it needs a guest library and a syscall-free
   thread kind WASIX lacks; the SDK runtime's imports block with
   `Atomics.wait` and cannot run in a worklet; a guest on the audio thread
   can stall or silence it; and a media player would still need a ring. Cite
   this report. (§8)
2. **Give the worklet the `WebAssembly.Memory`, not a buffer, and re-derive
   views by an identity check each quantum**, as
   `EM/src/audio_worklet.js:103-109` does. Or allocate each PCM ring as its
   own fixed `SharedArrayBuffer`. Decide which in §9.2 and add memory growth
   during playback to gate 3.
3. **Bootstrap each stream through the node's `processorOptions`** and use
   the node's own `port` for control. `AudioWorklet.port` is missing in
   Chrome and Safari as of this source
   (`EM/src/lib/libwebaudio.js:224-246`).
4. **Keep the worklet module tiny and self-contained.** No `TextDecoder`,
   `performance`, `setTimeout`, `crypto`, `fetch` or dynamic `import()`
   exist there (§3.1). Return the literal `true` from `process()`
   (`EM/src/audio_worklet.js:250-252`). Write zeros on underrun explicitly
   rather than relying on the previous block (§2.5).
5. **Define the position record as two halves under one sequence lock.** The
   worklet publishes `(currentFrame at block start, ring frames consumed,
   underrun frames)`. The page publishes `(contextTime, performanceTime +
   performance.timeOrigin, outputLatency)` from `getOutputTimestamp()`. The
   `GetPosition` import combines them, extrapolates, and sets `Estimated`
   when the page half is older than a stated age. (§7,
   `EM/src/lib/libcore.js:1368-1372`)
6. **Read the quantum from `renderQuantumSize || 128`** and pass a
   `latencyHint` when creating the context: `"playback"` for media streams,
   `"interactive"` when a guest asks for low latency. Emscripten exposes
   `latencyHint`, `sampleRate` and `renderSizeHint` on creation
   (`webaudio.h:35-40`). Creating the context at the stream's `sampleRate`
   lets the browser do the resampling the design assigns to the host
   (`DESIGN:727-728`).
7. **Map context states exactly**: `suspended` to `Blocked`, `running` to
   `Running`, `interrupted` to `Interrupted`, `closed` to `Failed`
   (`libwebaudio.js:146`). Treat a `processorerror` event on the node as
   `Failed` too (§3.1).
8. **Resume on activation events and also when
   `navigator.userActivation.hasBeenActive` is already true** at `Start`
   (`SDL3:280-284`). Do not use a once-only listener as
   `EM/src/lib/libcore.js:1735-1743` does.
9. **State what the ring does while `Blocked`**: hold (right for `<video>`,
   where `play()` rejects) or drain to nowhere at real-time rate (SDL3's
   choice, right for games). A descriptor flag can choose. (§6)
10. **One `AudioContext` per page, one worklet node per stream**, and keep
    each node's drain constant-time: all nodes share one thread
    (`DOC-AW:61-66`).
11. **Count underruns in the worklet (ring empty at a block) and, where the
    browser has it, read `AudioContext.playbackStats`** for device-level
    underruns the worklet cannot see (`WA` §1.33). Emscripten reports
    neither.
12. **Do not reserve a pull callback in `wasmer_media_v0`.** If low-latency
    synthesis is ever wanted, specify it as a separate optional module with
    its own guest library, using §8.2 (B) as the requirements list.

## Open questions

1. Does stock Chrome in late 2026 expose `AudioWorklet.port`, or is the
   `em-bootstrap` path still the one taken? The source only records the open
   tickets (`EM/src/audio_worklet.js:258-264`).
2. Is `performance` still absent from `AudioWorkletGlobalScope` in current
   Chrome, Firefox and Safari? Emscripten probes at run time
   (`EM/src/lib/libcore.js:1380`), which suggests it varies.
3. How stale may the page half of the position be before sync error is
   audible, given the page thread in the tab also does canvas work
   (`DESIGN:931`)? Gate 3 should measure it under a busy page thread, not
   only a busy guest.
4. Is `AudioContext.playbackStats` in stable Chrome, and does it count
   underruns caused by a slow worklet?
5. Does a `WebAssembly.Memory` posted to a worklet keep working after the
   memory grows on another thread in all three engines? Emscripten has only
   an interactive test for it (`EM/test/test_interactive.py:348-353`).
6. What does the SDK's memory growth look like in practice: can a PCM ring be
   allocated after the worklet captured the buffer? That decides item 2 of
   "adopt".
7. Should `Blocked` streams drain or hold by default (adopt item 9)? It
   changes what a guest pump sees from `Write`.
8. Is there any real consumer that needs the 3 ms latency a guest callback
   would give (a guest-implemented Web Audio graph in Nauta is the candidate)?
   If so, is 10 to 20 ms through a small ring and a pump thread acceptable
   instead? Not measured anywhere.
9. In hybrid mode, is the single-slot futex spin (§3.2) a real defect
   upstream? It was read, not run, and matters only as evidence of how
   second-class the worklet thread is even in Emscripten.
