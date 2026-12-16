# Emscripten's audio libraries: SDL1, SDL2, SDL3, OpenAL, and what real programs do

Research pass for `docs/plans/wasmer-media.md` (the design), 2026-11-11.
Nothing was built or run. Every claim is tagged **[V]** (read in source or
official documentation, cited) or **[I]** (inferred).

**Path prefixes used in citations**

| Prefix | Meaning |
|---|---|
| `EM/` | `third_party/emsdk/upstream/emscripten/` (Emscripten 6.0.0, `EM/emscripten-version.txt`) |
| `SDL2/` | `https://raw.githubusercontent.com/libsdl-org/SDL/release-2.32.10/` (the version the port pins, `EM/tools/ports/sdl2.py:8`) |
| `SDL3/` | `https://raw.githubusercontent.com/libsdl-org/SDL/release-3.4.2/` (the version the port pins, `EM/tools/ports/sdl3.py:12`) |
| `DESIGN` | `docs/plans/wasmer-media.md` |

The SDL port sources are not unpacked locally (`EM/cache/ports/` holds only
`emdawnwebgpu`), so SDL2 and SDL3 were read from the official repository at
the two pinned tags. The Emscripten documentation site is not in this
checkout either (`EM/site` does not exist); `https://emscripten.org/docs/porting/Audio.html`
was read on the web.

## 0. Summary

1. **None of the four libraries uses an AudioWorklet.** SDL1 (built in) and
   OpenAL schedule `AudioBufferSourceNode`s ahead of time from main-thread
   timers. SDL2 and SDL3 use the deprecated `ScriptProcessorNode`. SDL3's
   `main` branch on 2026-11-11 still does. [V]
2. **In all four, the application's audio code runs on the browser's main
   thread**, also when the program runs under `PROXY_TO_PTHREAD`. A busy main
   thread means silence or crackle. SDL's maintainer reproduces it "if I cook
   all my CPU cores" even with an 8192-frame buffer. [V]
3. **None exposes a real output clock.** `outputLatency`,
   `getOutputTimestamp` and `baseLatency` appear nowhere in the Emscripten
   6.0.0 tree, and SDL3's audio header has no latency, timestamp or position
   call. Programs sync video to "bytes still queued", which ignores the
   device buffer and the output latency. [V]
4. **Autoplay is hidden, and each library hides it differently**: OpenAL
   freezes, SDL1 fills its look-ahead and freezes, SDL2 and SDL3 keep calling
   the application and throw the samples away. [V]
5. **SDL3's driver interface fits the design's push ring well**: its device
   thread is a loop of "wait for the device" then "write one buffer without
   blocking". That is `AudioOutputWritable` then `wmediaAudioOutputWrite`.
   What the design does not yet pin down for it: a writable threshold in
   frames, what `Write` does while `Blocked`, and capture. [V for SDL, I for
   the mapping]

## 1. The four libraries, side by side

| | SDL1 (built in, `libsdl.js`) | SDL2 2.32.10 | SDL3 3.4.2 | OpenAL (`libopenal.js`) |
|---|---|---|---|---|
| Web Audio node | scheduled `AudioBufferSourceNode`, one per callback buffer | `ScriptProcessorNode` | `ScriptProcessorNode` | scheduled `AudioBufferSourceNode`, one per queued AL buffer per source |
| Driven by | `setTimeout` chain, plus a hook after every main-loop iteration | `onaudioprocess` | `onaudioprocess` | `setInterval` every 25 ms, plus every queue/play call |
| Thread of the app's audio code | browser main thread | browser main thread | browser main thread | the caller's thread; every call is proxied to the main thread |
| Model seen by C | pull callback (`SDL_AudioSpec.callback`) | pull callback; `SDL_QueueAudio` is built on it in SDL core | push into `SDL_AudioStream`, or a get-callback on the stream | queue of buffers on sources (push) |
| Buffer and look-ahead | callback buffer 128 to 524288 frames, power of two; 50 ms fixed delay plus up to 5 buffers scheduled ahead | the app's `spec.samples`; must be a size `createScriptProcessor` accepts | `2 x` default: 2048 frames at 44.1 or 48 kHz (42.7 ms at 48 kHz) | 100 ms look-ahead |
| Sample format at the device | U8, S16LSB, F32 converted in JS | F32 only; SDL converts | F32 only; SDL converts | 8-bit, 16-bit, F32 converted in JS at `alBufferData` |
| Sample rate | rounded up to 22050/32000/44100/48000/96000; Web Audio resamples each buffer | forced to `audioContext.sampleRate`; SDL resamples in Wasm | forced to `audioContext.sampleRate`; SDL resamples in Wasm | each buffer keeps its own rate, Web Audio resamples; `ALC_FREQUENCY` becomes `new AudioContext({sampleRate})` |
| Main thread busy | no callback runs; gap once the look-ahead is used up | `onaudioprocess` is late; gaps | same; reported upstream as crackling | nothing is scheduled; gap after about 100 ms |
| Capture | none | `getUserMedia` + `ScriptProcessorNode` | same | `ALC_EXT_capture`: `getUserMedia` + `ScriptProcessorNode`, 512 frames |

### 1.1 SDL1, built in

- `SDL_OpenAudio` is a JS library function marked `SDL_OpenAudio__proxy: 'sync'`
  (`EM/src/lib/libsdl.js:2362`) [V]. It stores the C callback pointer and
  calls it from JS: `{{{ makeDynCall('vppi', 'SDL.audio.callback') }}}(SDL.audio.userdata, SDL.audio.buffer, SDL.audio.bufferSize);`
  (`EM/src/lib/libsdl.js:2459`) [V].
- Each filled buffer becomes its own node, started at a computed time:
  `var playtime = Math.max(curtime + SDL.audio.bufferingDelay, SDL.audio.nextPlayTime);`
  then `source['start'](playtime)` and
  `SDL.audio.nextPlayTime = playtime + SDL.audio.bufferDurationSecs;`
  (`EM/src/lib/libsdl.js:2522-2555`) [V].
- Numbers: `SDL.audio.bufferingDelay = 50 / 1000;` (`:2434`),
  `numSimultaneouslyQueuedBuffers = Module['SDL_numSimultaneouslyQueuedBuffers'] || 5;`
  (`:2440`). The loop stops calling the callback once
  `secsUntilNextPlayStart >= SDL.audio.bufferingDelay + SDL.audio.bufferDurationSecs*SDL.audio.numSimultaneouslyQueuedBuffers`
  (`:2455-2456`) [V]. With 1024 frames at 44.1 kHz that is 50 + 5 x 23.2 =
  about 166 ms scheduled ahead [I, arithmetic].
- Why it is driven from two places, in the source's words: "This function
  gets "over-called" in both requestAnimationFrames and setTimeouts to ensure
  that we get the finest granularity possible ... This is because setTimeouts
  alone have very poor granularity for audio streaming purposes"
  (`EM/src/lib/libsdl.js:2442-2448`) [V]. The main-loop hook is
  `registerPostMainLoop(() => SDL.audio?.queueNewAudioData?.());` (`:2367`) [V].
- Buffer-size rules: `samples < 128 || samples > 524288` aborts, and a size
  that is not a power of two aborts (`:2414-2417`) [V].
- Rate: "Round the desired audio frequency up to the next 'common' frequency
  value" to 22050, 32000, 44100, 48000 or 96000 (`:2390-2406`), then
  `createBuffer(SDL.audio.channels,sizeSamplesPerChannel,SDL.audio.freq)`
  (`:2523`) on a context created with no rate (`:1203-1208`) [V]. So the
  browser resamples every buffer separately when the rates differ [I].
- Underrun is only logged, and only with assertions: "warning: Audio callback
  had starved sending audio by ... seconds" (`:2533-2537`) [V].
- `SDL_LockAudio: () => {}` and `SDL_UnlockAudio: () => {}` (`:2628-2629`) [V].
- History. Emscripten tried `ScriptProcessorNode` for SDL1 and removed it in
  v1.23.1 (2014): "Removed the support for using Web Audio ScriptProcessorNode
  to stream audio." and "Improved SDL audio streaming by using the main rAF()
  callback instead of a separate setTimeout() callback to schedule the audio
  data." (`EM/ChangeLog.md:5203-5205`, version header at `:5192`) [V]. The
  commit message gives the reason: it "doesn't improve in practice, generates
  a new set of compatibility bugs and is limited to one sampling frequency
  only"
  (`https://github.com/emscripten-core/emscripten/commit/9440047e4b99425032874d870683ca4a3c833e35`) [V].

### 1.2 SDL2

- The file opens with: "!!! FIXME: this currently expects that the audio
  callback runs in the main thread, in intervals when the application isn't
  running, but that may not be true always once pthread support becomes
  widespread." (`SDL2/src/audio/emscripten/SDL_emscriptenaudio.c:31-34`) [V].
- Output: `SDL2.audio.scriptProcessorNode = SDL2.audioContext['createScriptProcessor']($1, 0, $0);`
  with `$1 = this->spec.samples` (`:344`, `:378`) [V]. `onaudioprocess` stores
  `e['outputBuffer']` and runs `dynCall('vp', $2, [$3])` on
  `HandleAudioProcess` (`:345-355`) [V], which calls the application's
  callback (`:81`, `:85`) and copies interleaved f32 into the node's planar
  channels (`FeedAudioDevice`, `:36-61`) [V].
- Format: only `AUDIO_F32` is accepted, "web audio only supports floats"
  (`:245-259`) [V]. Rate: "limit to native freq",
  `this->spec.freq = EM_ASM_INT({ ... return SDL2.audioContext.sampleRate; })`
  (`:272-276`) [V]. SDL core then converts through an `SDL_AudioStream`
  (`:82-98`) [V].
- The backend declares `impl->ProvidesOwnCallbackThread = SDL_TRUE;` under the
  comment "no threads here", and its device lock is an empty function
  (`:385-401`) [V]. So SDL core starts no audio thread
  (`SDL2/src/audio/SDL_audio.c:1541-1556`) [V].
- Paused or disabled: the node keeps running and is fed silence (`:68-77`) [V].
- `ScriptProcessorNode` accepts only 256, 512, 1024, 2048, 4096, 8192 or
  16384 frames, as Emscripten's own OpenAL source notes
  (`EM/src/lib/libopenal.js:1798`) [V]. An SDL2 program that asks for another
  `samples` value gets an exception from `createScriptProcessor` [I].

### 1.3 SDL3

- Same node: `SDL3.audio_playback.scriptProcessorNode = SDL3.audioContext['createScriptProcessor']($1, 0, $0);`
  (`SDL3/src/audio/emscripten/SDL_emscriptenaudio.c:261`) [V]. `onaudioprocess`
  runs `dynCall('ip', $2, [$3])` on `SDL_PlaybackAudioThreadIterate`
  (`:271`, `:295`) [V].
- `device->spec.format = SDL_AUDIO_F32;  // web audio only supports floats`
  (`:176`), `device->spec.freq = MAIN_THREAD_EM_ASM_INT({ return Module['SDL3'].audioContext.sampleRate; });`
  (`:185`) [V].
- Buffer: `device->sample_frames = SDL_GetDefaultSampleFramesFromFreq(device->spec.freq) * 2;  // double the buffer size, some browsers need more, and we'll just have to live with the latency.`
  (`:186`) [V]. The default is 512 up to 22050 Hz, 1024 up to 48000 Hz, 2048
  up to 96000 Hz, else 4096, or the hint `SDL_HINT_AUDIO_DEVICE_SAMPLE_FRAMES`
  (`SDL3/src/audio/SDL_audio.c:151-170`) [V]. At 48 kHz that is 2048 frames,
  42.7 ms per callback [I, arithmetic].
- The thread claim, in the source: "technically, this is just runs in idle
  time in the main thread, but it's close enough to a "thread" for our
  purposes." followed by `impl->ProvidesOwnCallbackThread = true;`
  (`:314-315`) [V].
- Devices: `impl->OnlyHasDefaultPlaybackDevice = true;` (`:312`) [V]. There is
  no enumeration and no device-change handling in the file.
- `main` on 2026-11-11 is the same design: the directory holds only
  `SDL_emscriptenaudio.c` and `.h`
  (`https://api.github.com/repos/libsdl-org/SDL/contents/src/audio/emscripten?ref=main`),
  the file still calls `createScriptProcessor` at lines 225 and 259, and
  contains no "worklet"
  (`https://raw.githubusercontent.com/libsdl-org/SDL/main/src/audio/emscripten/SDL_emscriptenaudio.c`) [V].

### 1.4 OpenAL

- Emscripten's OpenAL is "its own implementation of the OpenAL 1.1 API, using
  the Web Audio API as a backend"
  (`https://emscripten.org/docs/porting/Audio.html`) [V].
- Constants: `QUEUE_INTERVAL: 25,` and `QUEUE_LOOKAHEAD: 100.0 / 1000.0,`
  (`EM/src/lib/libopenal.js:20-21`) [V]. Each context runs
  `setInterval(() => AL.scheduleContextAudio(ctx), AL.QUEUE_INTERVAL)`
  (`:2206`) [V].
- The scheduler walks a source's AL buffer queue and creates one
  `AudioBufferSourceNode` per buffer while `startTime < lookaheadTime`
  (`:133-135`, `:153-155`), started with
  `audioSrc.start(startTime, startOffset)` after
  `startTime = Math.max(startTime, src.context.audioCtx.currentTime);` under
  the comment "Sample the current time as late as possible to mitigate drift"
  (`:183-186`) [V]. Mixing, panning and gain are done by Web Audio nodes, not
  in Wasm (`:181`, `:449`) [V].
- Position is derived from `audioCtx.currentTime` against each node's
  scheduled start (`updateSourceTime`, `:215-318`) [V].
- **Underrun policy: time keeps running.** "The source hasn't finished yet,
  but there is no scheduled audio left for it. This can be because the source
  has just been started/resumed, or due to an underrun caused by a long
  blocking operation. We need to determine what state we would be in by this
  point in time so that when we next schedule audio playback, it will be just
  as if no underrun occurred." (`:273-276`) [V]. The audio that should have
  played during a stall is skipped, not played late.
- Rate: `alBufferData` creates `createBuffer(channels, frames, freq)` at the
  buffer's own rate (`:3696-3783`); `ALC_FREQUENCY` in the context attributes
  becomes `new AudioContext(options)` with `options.sampleRate = val`
  (`:2115-2120`, `:2167-2168`); `alcGetIntegerv(ALC_FREQUENCY)` returns
  `audioCtx.sampleRate` (`:2497`) [V].
- Hidden tab: scheduling stops on purpose when the main loop uses
  `requestAnimationFrame` and the document is not visible (`:89-94`,
  `:109-111`) [V]. The change log gives the reason: "Update OpenAL sources
  only when the browser window is visible to avoid occasional stuttering
  static glitches when the page tab is hidden." (`EM/ChangeLog.md:3914-3915`) [V].
- `alcDevicePauseSOFT` calls `ctx.audioCtx.suspend()` and clears the interval
  (`:2588-2590`); the resume re-arms the interval and calls
  `ctx.audioCtx.resume()` (`:2616-2617`) [V]. The pause is global state,
  `AL.paused` (`:2577-2580`) [V].
- Capture: one shared `AudioContext` (`:1664-1666`), `getUserMedia({audio: true})`
  (`:1890-1894`), a `ScriptProcessorNode` of 512 frames (`:1801-1805`) writing
  into a JS ring (`:1821-1886`), and "naive linear resampling" when the
  requested rate differs (`:2020-2046`) [V]. Until the user allows the
  microphone, "a "proxy" device is returned, which successfully captures no
  sample" (`https://emscripten.org/docs/porting/Audio.html`) [V].
- The documentation's rule for all of it: "Know that your application needs
  to yield to the Javascript main loop for audio processing to take place"
  (`https://emscripten.org/docs/porting/Audio.html`) [V].

## 2. Threads, `PROXY_TO_PTHREAD` and Workers

**How a pthread reaches the `AudioContext`.** A JS library function marked
`__proxy: 'sync'` is rewritten at link time into
`if (ENVIRONMENT_IS_PTHREAD) return proxyToMainThread(...)`
(`EM/src/jsifier.mjs:480-508`) [V]. `proxyToMainThread` serialises the
arguments and calls `_emscripten_run_js_on_main_thread`
(`EM/src/lib/libpthread.js:989-1031`), which for the synchronous mode calls
`emscripten_proxy_sync(q, target, run_js_func, &f)` on the main runtime
thread and returns `f.result` (`EM/system/lib/pthread/proxying.c:675-705`)
[V]. The calling thread is blocked until the main thread has run the
function. `MAIN_THREAD_EM_ASM` takes the same route
(`EM/src/lib/libcore.js:1602-1624`) [V].

| Library | Under `PROXY_TO_PTHREAD` |
|---|---|
| OpenAL | 93 functions in the file are `__proxy: 'sync'` (count of the string in `EM/src/lib/libopenal.js`) [V]. Every `alSourcef`, `alGetSourcei`, `alSourceQueueBuffers` from a pthread is a blocking round trip to the main thread. |
| SDL1 | 108 functions are `__proxy: 'sync'` in `EM/src/lib/libsdl.js` [V]. `SDL.audio` lives on the main thread, and the timers there call the C callback, so the application's audio callback runs on the main thread while `main()` runs on a pthread. `SDL_LockAudio` is empty (`:2628`), so nothing serialises the two [I]. |
| SDL2 | The JS is `MAIN_THREAD_EM_ASM` (`SDL2/.../SDL_emscriptenaudio.c:40`, `:214`, `:342`) [V]. The callback runs in `onaudioprocess` on the main thread. One read is not proxied: `EM_ASM_INT` at `:273-276` reads `Module['SDL2'].audioContext` on whichever thread opened the device, where it does not exist on a pthread [I]. |
| SDL3 | Fixed: the rate is read with `MAIN_THREAD_EM_ASM_INT` (`SDL3/.../SDL_emscriptenaudio.c:185`) [V]; upstream commit of 2025-05-25, "emscripten: Proxy Emscripten_GetSystemTheme and EMSCRIPTENAUDIO_OpenDevice to the main thread." (`https://api.github.com/repos/libsdl-org/SDL/commits?path=src/audio/emscripten/SDL_emscriptenaudio.c`) [V]. The mix still runs on the main thread: `SDL_PlaybackAudioThreadIterate` is called from `onaudioprocess` and takes `SDL_LockMutex(device->lock)` (`SDL3/src/audio/SDL_audio.c:1172-1176`) [V]. The browser main thread therefore waits on a mutex an application thread may hold [I]. |

**None runs audio in a Worker.** There is no `AudioContext` in a Worker; an
Emscripten maintainer in 2015: "we do have a current limitation that Web
Audio API (and hence SDL) is only available in the main thread" and "The SDL
audio callback runs on the main thread in between main event loop ticks, and
not in a separate thread."
(`https://github.com/emscripten-core/emscripten/issues/3925`) [V]. In a Wasm
Workers build a proxied function asserts instead: "attempt to call proxied
function ... from a Wasm Worker (where proxying is not possible)"
(`EM/src/jsifier.mjs:512-519`) [V].

**What it costs and what breaks.**
- "openAL is totally unusable since that proxies _everything_." and "I have
  noticed some issues re: audio locking the main thread if you have
  MAIN_THREAD_* proxy calls." (comments of 2021 and 2022,
  `https://github.com/emscripten-core/emscripten/issues/6009`, still open) [V].
- A program whose main loop waits for something the audio callback signals
  never gets it: "the SDLAudioCallback will never happen if one of my thread
  (the main loop in fact) is waiting on an event"
  (`https://github.com/emscripten-core/emscripten/issues/3925`) [V].
- Emscripten's own coverage is thin: every SDL and OpenAL audio test is in the
  interactive suite, which needs a person listening, and only one has a
  `proxy_to_pthread` variant (`EM/test/test_interactive.py:65-200`, variant at
  `:155-161`) [V].

## 3. Autoplay

**Emscripten's helper**, complete (`EM/src/lib/libcore.js:1731-1743`) [V]:

```js
  // Receives a Web Audio context plus a set of elements to listen for user
  // input events on, and registers a context resume() for them. This lets
  // audio work properly in an automatic way, as browsers won't let audio run
  // without user interaction.
  $autoResumeAudioContext: (ctx) => {
    for (var event of ['keydown', 'mousedown', 'touchstart']) {
      for (var element of [document, document.getElementById('canvas')]) {
        element?.addEventListener(event, () => {
          if (ctx.state === 'suspended') ctx.resume();
        }, { 'once': true });
      }
    }
  },
```

Added in 1.39.19 (2020): "Automatically resume AudioContexts on user input in
SDL and OpenAL (#10843)" (`EM/ChangeLog.md:2579`) [V]. Its limits, read from
the code:
- three events, `keydown`, `mousedown`, `touchstart`; two targets, `document`
  and the element with id `canvas`;
- each listener fires once and removes itself, so a context that is suspended
  again later is never resumed by it;
- only the state `'suspended'` is handled, although Emscripten's own
  `emscripten_audio_context_state` knows four:
  `['suspended', 'running', 'closed', 'interrupted']`
  (`EM/src/lib/libwebaudio.js:146`) [V];
- the reviewer's objection at the time: it "captures the first found canvas
  element. That might not be the one that is appropriate", answered with
  "This won't always work"
  (`https://github.com/emscripten-core/emscripten/pull/10843`) [V];
- `touchstart` is not an event that grants user activation; `touchend` is
  (HTML, "activation triggering input event", not re-read in this pass) [I].
  An open report matches: with OpenAL, audio "works as it is supposed to for
  keyboard and mouse input, but fails for touch input", and "If the
  `emscripten_set_touchstart_callback` call is not made, everything works as
  expected"; another user reports iOS failing
  (`https://github.com/emscripten-core/emscripten/issues/19763`, open) [V].

| Library | How it resumes | What the program sees while blocked |
|---|---|---|
| SDL1 | `autoResumeAudioContext(SDL.audioContext)` in `SDL_OpenAudio` (`EM/src/lib/libsdl.js:2507`) and `Mix_OpenAudio` (`:2662`) [V] | `currentTime` does not advance, so the callback is called until the look-ahead is full (about 5 buffers plus 50 ms, `:2455-2456`) and then no more. Those buffers play, stale, after the gesture [I]. |
| OpenAL | `autoResumeAudioContext(ac)` in `alcCreateContext` (`EM/src/lib/libopenal.js:2185`) and for capture (`:1677`) [V] | Sources stay `AL_PLAYING` with offsets that do not move, because position is computed from `currentTime` (`:215-318`). No error, no state [I]. |
| SDL2 | If the browser has `navigator.userActivation`, no listener at all. Otherwise the helper (`SDL2/.../SDL_emscriptenaudio.c:231-235`). When the context is suspended at open, a `setInterval` at the buffer period calls the application callback and, on each tick, `if (navigator.userActivation.hasBeenActive) { SDL2.audioContext.resume(); }` (`:359-377`) [V] | The callback keeps being called at the real rate and the samples are discarded: "the buffer that gets filled here just gets ignored, so the app can make progress and/or avoid flooding audio queues until we can actually play audio." (`:369-370`) [V] |
| SDL3 | Identical (`SDL3/.../SDL_emscriptenaudio.c:164-165`, `:276-293`) [V] | Identical. The timer is removed the first time `onaudioprocess` runs (`:263-268`) [V]. |

Two more things follow from the SDL code [I]:
- SDL polls the sticky flag from a timer instead of resuming inside an event
  handler. It needs no listener, so it does not depend on which element gets
  the event or on a handler that swallows it.
- The check for `'suspended'` happens once, at open. If the context is
  suspended or interrupted later, `onaudioprocess` stops, no timer exists, and
  the application's audio simply stops being asked for.

No library tells the program that it is blocked. There is no state, error or
event for it in any of the four.

## 4. Timing and A/V sync

**What exists.**
- A search of the whole Emscripten 6.0.0 tree (JS, C, headers, Python,
  Markdown, excluding `node_modules`) for `outputLatency`,
  `getOutputTimestamp` and `baseLatency` finds nothing [V]. `currentTime` and
  `currentFrame` are not exposed by `EM/src/audio_worklet.js`,
  `EM/src/lib/libwebaudio.js` or `EM/system/include/emscripten/webaudio.h`
  either (no match) [V].
- SDL3's public audio header contains no occurrence of "latency",
  "timestamp" or "position" (`SDL3/include/SDL3/SDL_audio.h`, 0 matches) [V].
  What it has is `SDL_GetAudioStreamQueued`: "This is the number of bytes put
  into a stream as input, not the number that can be retrieved as output."
  (`:1632-1635`) [V].
- SDL2's `SDL_GetQueuedAudioSize` returns
  `SDL_CountDataQueue(device->buffer_queue)`
  (`SDL2/src/audio/SDL_audio.c:630-648`) [V]: bytes SDL has not yet handed to
  the backend. It knows nothing of the `ScriptProcessorNode` buffer or of the
  output device.
- OpenAL: `AL_SEC_OFFSET`, `AL_SAMPLE_OFFSET` and `AL_BYTE_OFFSET` all come
  from `AL.sourceTell` (`EM/src/lib/libopenal.js:1113-1126`), which sums the
  durations of processed buffers and adds `bufOffset` (`:707-719`), itself
  `(currentTime - audioQueue[0]._startTime) * playbackRate` (`:271`) [V].
  There is no `AL_SOFT_source_latency` in the extension list (`:26-38`) and
  `ALC_REFRESH` is answered with `ALC_INVALID_ENUM` (`:2557-2562`) [V].
- SDL1: `SDL_GetTicks` is `Date.now() - SDL.startTime`
  (`EM/src/lib/libsdl.js:2031-2032`) and there is no queue-size call [V].

**How accurate.**
- OpenAL's offset is the position in the graph's time. It is ahead of what is
  heard by the output latency, which nothing in Emscripten reads [I]. It is
  sample-exact against the graph, and it keeps advancing through an underrun
  (§1.4).
- SDL2 and SDL3 programs that compute "written minus queued" are ahead of
  what is heard by one `ScriptProcessorNode` buffer (42.7 ms at SDL3's
  default, more for SDL2 programs that ask for 4096) plus the browser's own
  buffering plus the device latency [I].
- The usual SDL2 player pattern (ffplay's: the time the callback last ran,
  minus two hardware buffers, minus the unwritten part) assumes a callback
  that fires on a regular real-time period [I, from memory, not re-read in
  this pass]. On Emscripten the callback fires whenever the main thread is
  free, and while autoplay is blocked it fires from a `setInterval` and the
  data is thrown away (§3), so such a clock runs on although nothing is
  heard [I].

**Nauta's own Emscripten-era audio** did not use any of the four libraries.
Element playback delegated to a host media element on the main thread, "the
host element is the source of truth for the CLOCK"
(`src/embedder/BibMediaPlayer.cpp:10-13`) [V]. MSE audio went to "an
AudioContext sink" that "uses bounded AudioBufferSourceNode scheduling", "up
to 180 ms ahead", with the note that "AV synchronization under prolonged
buffering or heavy thread stalls still needs timing characterization"
(`docs/research/napi/wasm-media-source-2026-10-01/README.md:26-29`, `:76-81`;
code in `web/media-pcm-sink.js:13-16`) [V]. That is the SDL1 and OpenAL
technique, with the same missing clock.

## 5. SDL3's model and how the Emscripten backend maps it

**The application side.** "All audio in SDL3 revolves around SDL_AudioStream."
"An app opens an audio device and binds any number of audio streams to it,
feeding more data to the streams as available. When the device needs more
data, it will pull it from all bound streams and mix them together for
playback." "Audio streams can also use an app-provided callback to supply
data on-demand, which maps pretty closely to the SDL2 audio model."
(`SDL3/include/SDL3/SDL_audio.h:27-41`) [V].
- Push: `SDL_PutAudioStreamData(stream, buf, len)` (`:1442`). It never
  blocks and the stream queue is unbounded: "if there are gigabytes of data
  queued" is a documented case (`:1650-1654`) [V].
- Pull: `SDL_SetAudioStreamGetCallback` (`:1911`). "This callback is called
  _before_ data is obtained from the stream, giving the callback the chance
  to add more on-demand." (`:1870-1871`). It "may run from any thread"
  (`:1854-1858`) and "is not required to supply exact amounts; it is allowed
  to supply too much or too little or none at all" (`:1884-1887`) [V].
- Pause is logical: "Physical devices can not be paused or unpaused, only
  logical devices created through SDL_OpenAudioDevice() can be." (`:790-791`)
  [V]. A paused logical device contributes nothing and the physical device
  gets silence (`SDL3/src/audio/SDL_audio.c:1203-1209`, `:1230-1232`) [V].
- Default-device migration is SDL's job: it "can transparently migrate the
  logical devices to the correct physical device" (`SDL_audio.h:62-68`) [V].

**The driver side** (`SDL3/src/audio/SDL_sysaudio.h:149-171`) [V]:

```c
typedef struct SDL_AudioDriverImpl
{
    void (*DetectDevices)(SDL_AudioDevice **default_playback, SDL_AudioDevice **default_recording);
    bool (*OpenDevice)(SDL_AudioDevice *device);
    void (*ThreadInit)(SDL_AudioDevice *device);   // Called by audio thread at start
    void (*ThreadDeinit)(SDL_AudioDevice *device); // Called by audio thread at end
    bool (*WaitDevice)(SDL_AudioDevice *device);
    bool (*PlayDevice)(SDL_AudioDevice *device, const Uint8 *buffer, int buflen); // buffer and buflen are always from GetDeviceBuf, passed here for convenience.
    Uint8 *(*GetDeviceBuf)(SDL_AudioDevice *device, int *buffer_size);
    ...
    bool ProvidesOwnCallbackThread;  // !!! FIXME: rename this, it's not a callback thread anymore.
    bool HasRecordingSupport;
    bool OnlyHasDefaultPlaybackDevice;
    bool OnlyHasDefaultRecordingDevice;
} SDL_AudioDriverImpl;
```

The normal device thread (`SDL3/src/audio/SDL_audio.c:1311-1326`) [V]:

```c
    while (SDL_PlaybackAudioThreadIterate(device)) {
        if (!device->WaitDevice(device)) {
            SDL_AudioDeviceDisconnected(device);  // doh. (but don't break out of the loop, just be a zombie for now!)
        }
    }
```

and the rule inside one iteration: "PlayDevice SHOULD NOT BLOCK, as we are
holding a lock right now. Block in WaitDevice instead!" (`:1280`) [V]. SDL
starts that thread unless the backend sets `ProvidesOwnCallbackThread`
(`:1850-1853`) [V].

**The Emscripten mapping** does not use that thread. It sets
`ProvidesOwnCallbackThread = true` and calls one iteration from each
`onaudioprocess` (§1.3). `GetDeviceBuf` returns a malloc'd mix buffer and
`PlayDevice` copies it into the node's output buffer inside
`MAIN_THREAD_EM_ASM` (`SDL3/.../SDL_emscriptenaudio.c:34-58`) [V]. There is no
`WaitDevice`: the browser's pull is the wait.

**AudioWorklet in SDL: not now, and by decision.** Issue "Emscripten: use an
AudioWorklet?" was opened by SDL's audio maintainer in 2022 with the goal "we
want the audio callback off the main thread, without the overhead of proxying
from a pthread", and closed as not planned on 2024-05-20. The reasons given
in it: "it's not clear to me how a Worklet, which has no access to the app's
address space", "the worklet needs to call into arbitrary app code for the
SDL audio callback", a trial that "requires enabling threads", "using Audio
Worklets will carry the coop coep header burdens", and the conclusion
"AudioWorklets are just an optional backend if you're already using threads."
(`https://github.com/libsdl-org/SDL/issues/5465`) [V]. In 2025 the same
maintainer: "it literally doesn't work with pthreads, so it was a non-starter
for SDL" (`https://github.com/libsdl-org/SDL/issues/11930`) [V]. There is no
fallback chain; `ScriptProcessorNode` is the only path, and the `dummy`
driver on Emscripten is a `setInterval`
(`SDL3/src/audio/dummy/SDL_dummyaudio.c:62-69`) [V].

## 6. Problems reported upstream

| Problem | Source |
|---|---|
| SDL3 crackles constantly in its own example on Chromium and Firefox. The maintainer's answer was a bigger buffer (`SDL_AUDIO_DEVICE_SAMPLE_FRAMES=8192`), then the doubling commit ("Some systems seem to not keep up with the smaller buffer."), then: "Even if I set the buffer size to be massive, it still has issues under external load." and "it doesn't use a thread for audio, because the browser interface we use for it just runs in idle time in the main thread." Open since 2025-01-12. | `https://github.com/libsdl-org/SDL/issues/11930`; commit list at `https://api.github.com/repos/libsdl-org/SDL/commits?path=src/audio/emscripten/SDL_emscriptenaudio.c` [V] |
| SDL will not move to AudioWorklet (address space, threads, COOP/COEP). | `https://github.com/libsdl-org/SDL/issues/5465` [V] |
| SDL2 with pthreads: OpenAL "proxies _everything_"; `MAIN_THREAD_*` calls in the audio file lock the main thread. Open since 2017. | `https://github.com/emscripten-core/emscripten/issues/6009` [V] |
| The SDL audio callback is not a thread; a main loop that blocks starves it. | `https://github.com/emscripten-core/emscripten/issues/3925` [V] |
| Touch does not start audio (OpenAL); iOS intermittent. Open since 2023. | `https://github.com/emscripten-core/emscripten/issues/19763` [V] |
| OpenAL static and stutter when the tab is hidden; fixed by not scheduling while hidden. | `EM/ChangeLog.md:3914-3915` [V] |
| SDL1 "would queue audio too eagerly and cause stutter in some applications". | `EM/ChangeLog.md:4870-4871` [V] |
| Shared memory that can grow makes typed-array views in a worklet go stale; projects report a per-quantum cost or fix the memory size. | Third-party project reports only, found by search; no upstream Emscripten issue was located in this pass [I] |
| A real program (RetroArch) reports its `PROXY_TO_PTHREAD` build 20 to 30% slower because of proxied OpenAL and WebGL calls, and later added its own AudioWorklet driver that requires threads. | Search summaries of `https://github.com/libretro/RetroArch/pull/17586` and `/pull/17750`; the pages were not read in this pass [I] |

## 7. An SDL3 audio driver on the design's push ring

`DESIGN:1150` lists "an SDL3 audio driver" as one of three ports that must
run unchanged at the freeze (`DESIGN:1155`).

**It fits, and better than Web Audio fits SDL.** The design's output is the
shape of SDL's ordinary threaded backends, not of its Emscripten one [I]:

| SDL3 driver hook | wasmer-media |
|---|---|
| `Init` | `OnlyHasDefaultPlaybackDevice = true`, `HasRecordingSupport = false`, `ProvidesOwnCallbackThread = false`, so SDL starts its own device thread (a WASIX thread) |
| `OpenDevice` | `wmediaInstanceGetAudioOutputInfo` for the preferred rate; `device->spec.format = SDL_AUDIO_F32`; channels clamped to 2; `sample_frames` from `SDL_GetDefaultSampleFramesFromFreq`; `wmediaInstanceCreateAudioOutput`; `wmediaAudioOutputStart` |
| `WaitDevice` | wait until the ring has room for `sample_frames`: `wmediaInstanceWaitEvents` ended by `AudioOutputWritable`, checked against `GetPosition` (`bufferFrames - queuedFrames`); return false on `NoDevice` or `Failed` |
| `GetDeviceBuf` | a mix buffer in guest memory |
| `PlayDevice` | `wmediaAudioOutputWrite`; it "is partial and never blocks" (`DESIGN:715`), which is exactly SDL's "PlayDevice SHOULD NOT BLOCK" |
| `CloseDevice` | `wmediaAudioOutputDestroy` |

The design's thread rule matches: "A thread that waits needs its own
instance, so an audio pump thread creates one" (`DESIGN:204-205`), and SDL's
device thread is the only thread that waits and writes.

**What SDL needs that the design does not yet state.**

1. **A writable threshold in frames, and a small ring.** `PlayDevice` must
   take the whole buffer ("buffer and buflen are always from GetDeviceBuf"),
   so the wake must mean "at least `sample_frames` free". The merged design
   says only that the record carries "free frames" (`DESIGN:552`) and is
   "paced by ring consumption" (`DESIGN:716`). The panel drafts had the field
   (`writableThreshold`, "free frames at which AudioOutputWritable is queued;
   0 = half", `panel/design-a.md:455`; `lowWaterFrames`,
   `panel/design-c.md:821`) and the ABI judge listed `SetWritableThreshold`
   as worth keeping (`panel/judge-abi.md:119`). The second half matters as
   much: a driver that writes whenever one buffer is free fills the ring, and
   a 500 ms default ring (`panel/design-a.md:1150`) is then 500 ms of latency
   for a game. The driver needs either a low-water mark on queued frames or a
   ring it can request at two or three SDL buffers. [I]
2. **What happens while `Blocked`.** If the ring does not drain, `WaitDevice`
   never returns. A get-callback application is then simply not called, which
   is harmless. A push application that calls `SDL_PutAudioStreamData` every
   frame grows its stream without bound; that is the case SDL's Emscripten
   backend handles by consuming and discarding in real time ("avoid flooding
   audio queues", §3). The driver can do the same if it sees `Blocked`
   promptly, which the design gives it (`AudioOutputStateChanged`,
   `GetPosition().state`). The design should say what `Write` returns while
   `Blocked` (zero frames once the ring is full, presumably) so the driver's
   behaviour is specified and not found by experiment. [I]
3. **Capture.** The design has no audio input (no occurrence of capture,
   microphone or `getUserMedia` in `DESIGN`). All three Emscripten backends
   that have a notion of it implement it (§1). The port would report
   `HasRecordingSupport = false`. [V for both facts]
4. **A thread.** The mapping above needs a guest thread. A guest built
   without threads has no one to call `Iterate`, because the host never
   calls the guest; SDL's Emscripten port without `-pthread` defines
   `SDL_THREADS_DISABLED` (`EM/tools/ports/sdl3/SDL_build_config.h:235-236`)
   and relies on the browser calling in. Such a guest would have to pump
   from its main loop, with Emscripten's starvation. [I]

**What SDL does not need.**
- *Device enumeration*: `OnlyHasDefaultPlaybackDevice` is what the
  Emscripten backend ships with (`SDL3/.../SDL_emscriptenaudio.c:312`) [V].
- *Formats other than f32*: SDL converts; both Emscripten backends force F32
  (§1.2, §1.3) [V].
- *Rate negotiation beyond one number*: the backend sets `spec.freq` to the
  device rate and SDL resamples; the design's "opens at the device's
  preferred rate, or at its own with the host resampling" (`DESIGN:727-728`)
  covers both choices [V for SDL, I for the fit].
- *Pause*: SDL never pauses the physical device; it writes silence (§5). So
  `wmediaAudioOutputPause` is unused, and the output runs, and the browser's
  `AudioContext` with it, for as long as the device is open [I].
- *A clock*: SDL has no call to put `GetPosition` behind (§4). An SDL
  application cannot benefit from the design's position clock without going
  around SDL [I].
- *More than two channels*: SDL downmixes to the device's channel count [I].

## What this confirms in the wasmer-media design

- **Push with look-ahead is where Emscripten itself ended up.** Its two
  built-in libraries schedule audio ahead from the application side (SDL1: 5
  buffers plus 50 ms; OpenAL: 100 ms), Emscripten removed
  `ScriptProcessorNode` pull from SDL1 in 2014, and Nauta's own Emscripten-era
  PCM sink did the same with 180 ms. The design's "Push, into a host ring"
  (`DESIGN:710`) is the same idea with the scheduling moved out of the main
  thread. [V for the facts]
- **A pull callback into application code is the part that fails.** SDL2 and
  SDL3 kept one (`ScriptProcessorNode` on the main thread) and have an open
  crackling bug that buffer size does not fix; SDL declined AudioWorklet
  because the callback "needs to call into arbitrary app code". The design's
  rejection of "A pull audio callback" (`DESIGN:169`) reaches the same
  conclusion. [V]
- **"the audio pump belongs on a guest thread that is not the main one"**
  (`DESIGN:741`). Every Emscripten library runs application audio on the main
  thread and every one starves there. [V]
- **"`AudioOutputWritable` is paced by ring consumption, not by timers"**
  (`DESIGN:716`). SDL1's source says why: "setTimeouts alone have very poor
  granularity for audio streaming purposes" (`EM/src/lib/libsdl.js:2445-2446`). [V]
- **`Blocked` as a first-class state** (`DESIGN:731`). None of the four
  libraries reports it, and they behave in three different ways while
  blocked (§3). [V]
- **A position clock with latency applied** (`DESIGN:718-722`). Nothing in
  Emscripten or SDL has one; no code in the Emscripten tree reads
  `outputLatency` or `getOutputTimestamp`. The design's page half
  (`DESIGN:955-956`) is new ground, which is also why gate 3 has no prior
  measurement to lean on. [V]
- **f32 at the device and the device's own rate** (`DESIGN:710`, `:727`).
  SDL2 and SDL3 do exactly that on the web. [V]
- **No per-call trip to the page thread.** OpenAL under `PROXY_TO_PTHREAD`
  (93 synchronously proxied functions, "totally unusable") is the measured
  cost of the alternative; a ring in shared memory avoids it. [V for OpenAL,
  I for the comparison]
- **An SDL3 driver is a fair freeze-gate consumer for playback.** Its
  `WaitDevice` and non-blocking `PlayDevice` are the design's writable event
  and partial write. [I]

## What this contradicts or weakens

1. **Design sentence:** "A pull audio callback | CoreAudio and AudioWorklet
   pull on real-time threads a Wasm guest cannot run on" (`DESIGN:169`).
   **Finding [V]:** as a statement about Wasm it is too strong. Emscripten
   runs the program's own Wasm on the AudioWorklet thread: "Added support for
   Wasm-based AudioWorklets for realtime audio processing (#16449)"
   (`EM/ChangeLog.md:1352`, version 3.1.32), with a test that combines it
   with pthreads (`EM/test/test_interactive.py:296`). What is true is
   narrower: a WASIX guest under the "nothing is called back" rule
   (`DESIGN:185`) cannot be entered there, and SDL found the general case
   unworkable for arbitrary application code. The rejection stands; the
   reason should be reworded.
2. **Design sentence:** "The page half resumes the context inside every
   activation event (keydown, mousedown, pointerup, touchend)."
   (`DESIGN:734-735`). **Finding [I]:** the event list is better than
   Emscripten's (`keydown`, `mousedown`, `touchstart`, once, on `document`
   and `#canvas`), whose touch path has an open failure report. But listeners
   alone are what SDL2 and SDL3 moved away from: on browsers with
   `navigator.userActivation` they register no listener and poll
   `hasBeenActive` from a timer. Listeners miss events another handler
   consumes, and miss a context that is suspended or `interrupted` again
   later. The sentence is weakened as a complete mechanism, not refuted.
3. **Design sentence:** "Silence played for an underrun does not advance the
   count." (`DESIGN:721-722`). **Finding [V]:** Emscripten's OpenAL takes the
   opposite policy on purpose, "it will be just as if no underrun occurred"
   (`EM/src/lib/libopenal.js:273-276`): time runs on and the late audio is
   skipped. Both are defensible. The design's is right for an audio-master
   media clock; for an SDL or OpenAL consumer (a game) it means every
   underrun leaves the stream that much later than the picture unless the
   guest discards. The design has `Discard` but does not state this
   consequence.
4. **Design sentence:** "Three small ports run: an SDL3 audio driver, ..."
   (`DESIGN:1150`). **Finding [V]:** the design has no capture, and SDL2,
   SDL3 and OpenAL on Emscripten all implement it. The port can cover
   playback only, so the freeze gate does not exercise an input path at all.
5. **Design sentence:** "`AudioOutputWritable` | mailbox | free frames"
   (`DESIGN:552`). **Finding [I]:** not wrong, but incomplete for the SDL3
   port: without a threshold in frames and a way to keep the queued level
   low, the port either spins or carries the whole ring as latency (§7,
   item 1).

## What the design should adopt

1. **Reword the pull-callback rejection** to the real reason: the host never
   calls the guest, and SDL's experience that a worklet cannot run arbitrary
   application code; cite Emscripten's Wasm Audio Worklets as the existing
   counter-example. Source: `EM/ChangeLog.md:1352`,
   `https://github.com/libsdl-org/SDL/issues/5465`.
2. **Put the writable threshold in the output descriptor, in frames, and
   state the minimum ring.** Take `writableThreshold` or `lowWaterFrames`
   from the panel drafts. A driver must be able to ask for "wake me when N
   frames are free" with N equal to its buffer, and to keep the queued level
   at two or three buffers. Source: `SDL3/src/audio/SDL_audio.c:1280`,
   `:1311-1326`; `panel/design-a.md:455`; `panel/design-c.md:821`.
3. **Specify `Write` while `Blocked`, and consider SDL's answer.** State that
   the ring fills and `Write` then takes zero frames. Offer, as a descriptor
   flag or as documented driver practice, "consume and discard at the real
   rate while blocked", which is what SDL2 and SDL3 do so that applications
   keep running and queues do not grow. Source:
   `SDL3/src/audio/emscripten/SDL_emscriptenaudio.c:276-293`.
4. **Resume by two mechanisms and for two states.** Keep the activation
   listeners (never once-only), and add a check of
   `navigator.userActivation.hasBeenActive` whenever the context is not
   running; treat `interrupted` like `suspended`; watch `statechange` for a
   later suspension. Source: `EM/src/lib/libcore.js:1735-1743`,
   `SDL3/.../SDL_emscriptenaudio.c:280-283`, `EM/src/lib/libwebaudio.js:146`,
   `https://github.com/emscripten-core/emscripten/issues/19763`.
5. **Tell the guest before `Start` that a gesture is needed.** The panel had
   `WMEDIAAudioOutputInfo.flags & GestureRequired`
   (`panel/design-a.md:1211`); the merged design does not mention it. No
   Emscripten library can answer that question, and a guest browser needs it
   to reject `play()` correctly.
6. **State the underrun consequence** next to the "does not advance" rule:
   late data plays late; a consumer that wants to stay on wall time calls
   `Discard`. Source: `EM/src/lib/libopenal.js:273-276`.
7. **Keep control calls off the synchronous path.** `Create`, `Start`,
   `Pause` and `SetVolume` need the page thread. They should post and report
   by state record, never block the caller until the page thread answers.
   Emscripten's synchronous proxying is the cautionary case, and
   `panel/judge-abi.md:90` (A12) already asks for it. Source:
   `EM/system/lib/pthread/proxying.c:675-705`,
   `https://github.com/emscripten-core/emscripten/issues/6009`.
8. **Reserve audio input** (a feature name and a place in the object list)
   even if it is not built in v0, so that SDL- and OpenAL-class consumers
   have somewhere to go. Source: §1 capture rows.
9. **Make the SDL3 port a test of the hard cases**, not of a sine wave: an
   application that pushes unconditionally, one that uses the get-callback, a
   start while blocked, a logical pause (silence keeps flowing), a 1 s
   main-thread stall with the device thread alive, and the queued latency
   read from `GetPosition`. These are the cases where the Emscripten backends
   differ or fail (§3, §6).
10. **Drop S16 input unless something measures a need.** Every web backend
    converts to f32 in the library. Source:
    `SDL3/.../SDL_emscriptenaudio.c:176`.

## Open questions

1. Does `AudioContext.resume()` called from a timer, after sticky activation
   and outside any event handler, succeed in Safari and Firefox as it does
   for SDL in Chrome? SDL relies on it wherever `navigator.userActivation`
   exists; nothing read here says where it fails.
2. Who posts `AudioOutputWritable` in the browser host: the AudioWorklet's
   `process()` directly (an `Atomics.notify` from the audio thread), or the
   page thread on a message from it? The second makes the SDL device thread's
   wake depend on the page thread again, which is the failure every
   Emscripten library has. Gate 1 measures a wake from a worker, not from a
   worklet.
3. What is the smallest ring the browser host can offer against a 128-frame
   render quantum, and what wake-to-write latency does a WASIX thread achieve?
   Together they set whether an SDL game can run at two buffers of latency.
4. Should the SDL3 driver consume and discard while `Blocked` (SDL's web
   behaviour, clock runs on) or stall (the design's default, clock stops)?
   The two give different results for a get-callback application that drives
   its game logic from the audio callback.
5. Does the freeze need a second consumer with a mixer thread of its own,
   such as OpenAL Soft, whose backends have the same wait-and-write shape?
   Emscripten's OpenAL shows the cost of doing AL in JS on the page thread;
   it says nothing about AL Soft compiled into the guest.
6. For a guest without threads, is audio simply unsupported, or does the
   design promise a main-loop pump with documented starvation?
7. The memory-growth problem with shared memory inside a worklet was found
   only in third-party reports. Does it apply to the design at all? The
   worklet reads a ring owned by the host, not guest memory, which suggests
   not; this was not verified.
8. SDL2 is not a named consumer. Its driver interface has the same
   wait/play/get-buffer shape and a real audio thread when the backend does
   not provide one (`SDL2/src/audio/SDL_audio.c:1541-1556`). Is an SDL2 port
   wanted, given how much existing software is still SDL2?
