# wasmer-media: video and audio for WASIX guests (design for review, 2026-11-11)

**Status:** design for owner review. No part of wasmer-media has been built.
The only code run for this document is a set of VideoToolbox, AudioToolbox
and wgpu probes on one Mac (§9.1). Their sources are in
`docs/research/wasmer-media-2026-11-11/videotoolbox/probes/`.

**Goal:** a fourth sibling of wasmer-napi, wasmer-webgpu and wasmer-gui: one
C header whose functions are Wasm imports, served by a native Rust host and by
a JS host in the browser, that lets a guest decode, encode and *output* video
and audio. Natively it uses the OS frameworks (VideoToolbox and AudioToolbox,
Media Foundation, VA-API). In a browser it uses WebCodecs and Web Audio. The
bar is that YouTube- and TikTok-class playback is smooth and cheap in Nauta, on
both hosts.

**Inputs** (all under `docs/research/wasmer-media-2026-11-11/`):
- nine research reports: `siblings.md`, `nauta-consumer.md`, `webcodecs.md`,
  `mse-eme-sites.md`, `apple.md`, `windows.md`, `linux-android-software.md`,
  `prior-art-apis.md`, `output-sync.md`;
- a VideoToolbox pass with probes run on this machine: `videotoolbox/`;
- a review of how Emscripten 6.0.0, its SDL and OpenAL layers, and Nauta's
  own Emscripten build handle audio, video frames and pacing: `emscripten/`;
- three complete competing designs and three adversarial judgements:
  `panel/design-{a,b,c}.md`, `panel/judge-{abi,perf,risk}.md`.

**Tags:** [V] means read in a primary source or measured, with the citation in
the report named. [I] means inferred. A report is cited as `name §section`.

## 0. In one page

**Is WebCodecs strong enough?** For the codec half, yes. Its shape (configure,
decode one access unit, flush, reset, close; codec strings and `description`
bytes from the codec registry; frames with explicit close) is an input every
backend can be driven from: a browser almost as it is; VideoToolbox and a
decoder MFT after the host converts framing, parses parameter sets and
reorders; VA-API and D3D11 video after the host parses the whole bitstream
(`webcodecs §8`, `apple §2`, `windows §3`, `linux-android-software §1`,
§9.1). It is not enough alone:

- It has **no output**: nothing for audio devices, clocks, or getting a frame
  into a GPU texture from C.
- It **cannot carry DRM**: encrypted chunks are unsupported (`webcodecs §7`) [V].
- A C ABI must add what WebCodecs leaves to JavaScript or to the browser:

| Addition | Why |
|---|---|
| An event queue | Callbacks and promises are event-loop tasks; a guest blocked in a wait never sees them. |
| Frame handles with explicit close, and a stated budget | No garbage collector; a decoder stalls silently when frames are held. |
| Bounded input (`WouldBlock`) | `decodeQueueSize` only reports; it does not push back. |
| A decode-only flag and a per-chunk cookie | Seek pre-roll, and matching outputs to inputs without relying on timestamps. |
| Session loss that is not fatal | WebCodecs closes the codec on any error; platform sessions die on sleep and wake. |
| `Reset` that keeps the configuration | A seek must not recreate a platform session. |
| A synchronous capability answer with a support class | WebCore's `canPlayType` is synchronous; browsers answer by promise. |

Presentation-order output is something WebCodecs already requires; natively
the host has to do the reordering itself.

**What role does MSE play?** None in tier 1. Every engine keeps MSE's
coded-frame processing, track buffers and eviction in engine code; only
WebKit on Apple platforms hands container bytes to the OS, through a private
parser (`mse-eme-sites §2`) [V]. Nauta already runs WebCore's MSE inside the
guest. MSE contributes *requirements* to the codec API: reconfigure at a key
frame without tearing down, pre-roll after a seek, drain then resume, and
truthful capability answers, because YouTube picks its formats from them. The
one place a byte-stream append could return is DRM in a browser host, where
only a real `<video>` can reach the browser's CDM (§8).

**The design:**

1. **Tier 1, `wasmer_media_v0`, the surface that freezes.** Five things:
   WebCodecs-shaped codecs, opaque frame and audio-data handles, a path from a
   frame into the guest's WebGPU device, a push audio output with a position
   clock, and capability queries. 68 imports, in wasmer-gui's house style: the
   host never calls the guest, results are polled event records, every
   function returns a status, and only the wait blocks.
2. **The guest keeps** demuxing, MSE, the media clock and the choice of which
   frame to show. The host gives it what it needs to decide: the audio
   position as (frames heard, host time), and frame timestamps on the clock
   wasmer-gui already uses.
3. **Frames reach WebGPU through wasmer-webgpu**, not through guest memory.
   wasmer-media names a frame with an unguessable 128-bit id bound to a device.
   wasmer-webgpu gains three imports: a copy into a guest texture (the one
   form both hosts can build), and natively an import of the frame's planes
   as textures with no copy.
4. **Tier 2 is designed here and built later, as a separate import module:** a
   host-owned renderer and video layer. It is the only route to DRM,
   Picture in Picture, overlay-level power use, and video that stays smooth
   while the guest's main thread is busy. It is kept out of the frozen surface
   because three different engines would have to implement one contract and
   none of that has been tried (`panel/judge-abi`, B blocker).
5. **The default host ships no codec source.** Codecs come from the OS, the
   GPU or the browser. The guest's own FFmpeg stays the last fallback, for
   H.264 and AAC only, which is all it is built with. This has a cost per
   host and is yours to decide (§13, decision 11).

**What this replaces in Nauta:** the `/bib-media/h264` file device, the
VideoToolbox code in the launcher, the NAPI WebCodecs provider and the plane
pool. MSE, the MP4 parsers and pacing stay (§10).

**What was probed.** The macOS APIs the backend will call were exercised in
43 standalone probe programs, each rebuilt and re-run by a second reviewer,
on one machine (M5 Max, macOS 27.0): VideoToolbox decode and encode,
AudioToolbox decode, an output unit fed silence, and a hardware-decoded frame
of a synthetic stream sampled through wgpu 29 with no copy (§9.1). No
wasmer-media code exists. The probes confirmed the shape and corrected a
dozen details, among them that the host must reorder, must parse parameter
sets itself, and must hold a decoder surface in use for as long as a texture
can read it.

**What is not proven.**
- *Browser.* Three assumptions decide the architecture and none has been
  measured: that a host-owned worker can wake a blocked guest through shared
  memory, that a `VideoFrame` stays GPU-backed after a hop between workers,
  and that a browser's audio position is good enough to be the master clock.
  §11 puts those experiments before any spec is written.
- *macOS.* Nothing was played audibly, so "frames heard" rests on the
  drivers' latency numbers; no A/V sync was run; sleep and wake, real picture
  content, and any chip other than this one are untested.
- *Windows and Linux* are designed from documentation and other engines'
  source only.

**What v0 does not deliver by itself.**
- In the tab, video does not stay smooth while Nauta's main thread is busy.
  That needs Nauta's independent compositor thread, which is opt-in and
  last measured slower than without it, or tier 2 (§13 decision 10, §14).
- VP9 and Opus from YouTube need a WebM demuxer in the guest, which does not
  exist (§10).
- YouTube stops serving Nauta after about a minute for attestation reasons
  that have nothing to do with media (§12).

**Decisions that are yours** are in §13. The ones that change the most work:
whether the renderer tier waits, whether in-process OS decoders are allowed by
default on Windows and Linux, and whether the default host ships any software
codec. In-tab Safari is settled: Chrome first.

## 1. Where things live

```
 guest (Wasm)                          host
 ───────────────────────────────       ──────────────────────────────────────
 demux (MP4 today), MSE buffers        wasmer_media_v0
 media clock, frame choice               codecs      VideoToolbox / MFT / VA-API
 A/V sync policy                                     / WebCodecs / headless
 optional software decoder (FFmpeg)      frames      host objects, never pixels
        │ chunks, PCM                    audio out   ring + device, position
        ▼                                capability  truthful, cached
 <wasmer/media.h>  ───────────────►
        │ external image id            wasmer_webgpu_v0 (+ media seam)
        ▼                                copy frame into a guest texture
 <webgpu/webgpu_wasix.h> ──────────►     import frame planes (native)
                                       wasmer_gui_v0
                                         one wait point, one clock
```

**In the host:** anything that needs the platform: decoding, encoding, the
audio device, and the GPU surface a decoded frame lives on.

**In the guest:** anything that is portable bookkeeping. Containers, MSE,
HLS and DASH manifests, text tracks, and every site-specific protocol
(YouTube's SABR, for one) are guest code or page JavaScript.

**Rejected:**

| Rejected | Why |
|---|---|
| MSE byte-stream append in the core ABI | No engine gives container bytes to the OS except through a private Apple parser (`mse-eme-sites §2`, `apple §5.1`) [V]. A native host would need its own demuxers. Reserved only for browser DRM (§8). |
| AVFoundation as the tier-1 backend (`AVPlayer`, or `AVSampleBufferDisplayLayer` with its synchronizer) | `AVPlayer` gives no access to samples. The sample-buffer renderers decode and present inside a `CALayer`, so the guest cannot composite the frames itself (`apple §5`, §9.1). They are the macOS backend of tier 2. Tier 1 uses VideoToolbox and AudioToolbox, the layer AVFoundation itself sits on. |
| Media Foundation's `IMFSourceReader` or `IMFMediaEngine` as the tier-1 backend | Both own the demuxer, the clock and the renderer; they fit `<video src>`, not `Decode` (`windows §1`) [V]. Tier 1 drives decoder MFTs by hand. The Media Engine is the tier-2 and PlayReady route. |
| A stateless decode API (guest parses, host submits picture parameters) | Cannot be implemented on VideoToolbox, MFTs or WebCodecs, and still exposes slice data to the driver (`panel/design-c §2`). |
| Callbacks into the guest | Breaks the sibling rule and cannot reach a guest blocked in `Atomics.wait` (`siblings §3`) [V]. |
| Guest code on the audio thread (a pull callback) | Possible in a browser: Emscripten's Wasm Audio Worklets call program Wasm once per render block, through a second instance of the module on the shared memory (`emscripten/audio-worklet`) [V]. Declined for v0 for four reasons. It is a call from host to guest, which no sibling has. It needs a guest library and a kind of thread WASIX lacks: one entered once per block that makes no blocking call, where the Wasmer SDK's imports park with `Atomics.wait`, which a worklet forbids. Natively the same call would put guest code on the CoreAudio or WASAPI device thread. And all streams of a page share one audio thread, so a guest that traps or overruns there silences every stream. None of Emscripten's own audio libraries uses it: SDL2, SDL3 and OpenAL all run the application's audio on the main thread, and crackle when it is busy. |
| Pixels through guest memory as the normal path | It is today's cost: two or three CPU copies per frame and about 10% dropped frames in the tab (`nauta-consumer §1`) [V]. |
| A file-device transport | It existed to avoid new imports. The guest now imports three host modules already (`nauta-consumer §5`) [V]. |

## 2. House rules

These are wasmer-gui's, taken as they are (`siblings §1-5`) [V]:

- Import module `wasmer_media_v0`, header `<wasmer/media.h>`, prefix `wmedia`
  / `WMEDIA`. No guest library.
- Every function that can fail returns `WMEDIAStatus` (the version and
  feature queries and the destroy and close functions do not, as in gui).
  `Unimplemented = 0`, so an import a host lacks is a stub that returns zero
  and a newer guest starts on an older host.
- The guest allocates. The host copies within a call, bounds-checked, and
  never keeps a guest pointer or writes guest memory after a call returns.
- Nothing is called back. Events are self-sized records the guest polls.
  Long operations are tagged requests that complete as exactly one record.
- Features are asked for (`wmediaHasFeature`), and a feature means "the host
  can, and the embedder allows". Nothing is imitated.
- The module only grows: new calls, new records, new chained structs.

Four places where wasmer-media deliberately differs:

| Difference | Why |
|---|---|
| Frames and audio data live in their own handle table with a wide generation, and a slot whose generation saturates is retired. | gui's 12-bit generation over a LIFO free list wraps in about 68 s when a slot is reused 60 times a second, after which a stale frame handle names a live frame (`panel/judge-abi`, read in `GUI/src/host/table.rs`) [V]. |
| The event queue cannot overflow. Every record is either *owed* (its slot is reserved when the call that causes it is accepted, else the call answers `LimitExceeded`) or a one-slot *mailbox*. `EventsLost` is defined and never produced. | A lost `VideoFrameOutput` would leak a frame handle. |
| Media-only statuses start at `0x100`. | gui's shared list `0x00-0x0D` can grow without colliding. |
| A host with media disabled still serves the module, as stubs. | One guest binary starts everywhere; a missing codec is a run-time answer. (Owner decision 7.) |

**Threads.** Any function may be called from any guest thread. The host
serialises calls on one object; a guest feeds a decoder from one thread at a
time. An object's records go to the instance it was created on, which one
thread polls. Frame and audio-data handles are valid on every guest thread,
on every host, and outlive the decoder that produced them. A thread that
waits needs its own instance, so an audio pump thread creates one.

**Where hosts may differ, a feature bit says so.** `DroppedChunkErrors` (a bad
chunk is skipped without losing the session), `ResetKeepsConfiguration`
(cheaply; gate 6), `VideoFrameCopyToSync`, `ExternalImagePlanes`,
`EncoderFrameDropped`. The headless host has all of them.

## 3. The API

### 3.1 Objects

| Handle | What it is |
|---|---|
| `WMEDIAInstance` | The event queue, the clock, the capability cache. One per waiting thread. |
| `WMEDIAVideoDecoder`, `WMEDIAAudioDecoder` | WebCodecs decoders. |
| `WMEDIAVideoEncoder`, `WMEDIAAudioEncoder` | WebCodecs encoders. In the header and the headless host from the first milestone; real backends later (§12). |
| `WMEDIAVideoFrame` | A decoded picture that stays in the host: an IOSurface, a D3D texture, a `VideoFrame`, or planes in host memory. |
| `WMEDIAAudioData` | A block of decoded PCM in the host. |
| `WMEDIAAudioOutput` | A stream to an output device: a host ring buffer and a position clock. |

Four typed codec handles, not one handle with a kind: the C compiler then
rejects `Decode` on an encoder (`panel/judge-abi`, C major).

### 3.2 Functions

68 imports: 50 for decode and output, 18 for encode. Only
`wmediaInstanceWaitEvents` blocks.

```c
/* Global (4) */
uint32_t     wmediaGetVersion(void);
WMEDIABool   wmediaHasFeature(WMEDIAFeatureName feature);
WMEDIAStatus wmediaGetFeatures(size_t capacity, WMEDIAFeatureName* features, size_t* count);
WMEDIAStatus wmediaCreateInstance(const WMEDIAInstanceDescriptor*, WMEDIAInstance*);

/* Instance (16) */
void         wmediaInstanceDestroy(WMEDIAInstance);
WMEDIAStatus wmediaInstanceGetInfo(WMEDIAInstance, WMEDIAInstanceInfo*);
WMEDIAStatus wmediaInstancePollEvents(WMEDIAInstance, void* buffer, size_t capacity, size_t* written);
WMEDIAStatus wmediaInstanceWaitEvents(WMEDIAInstance, uint64_t timeout, WMEDIAWaitReasons*);
WMEDIAStatus wmediaInstanceWake(WMEDIAInstance);
WMEDIAStatus wmediaInstanceGetTime(WMEDIAInstance, uint64_t* nanoseconds);
WMEDIAStatus wmediaInstanceGetSupport(WMEDIAInstance, const WMEDIASupportQuery*, WMEDIASupportInfo*);
WMEDIAStatus wmediaInstanceRequestSupport(WMEDIAInstance, size_t count, const WMEDIASupportQuery*, uint64_t tag);
WMEDIAStatus wmediaInstanceCreateVideoDecoder(WMEDIAInstance, WMEDIAVideoDecoder*);
WMEDIAStatus wmediaInstanceCreateAudioDecoder(WMEDIAInstance, WMEDIAAudioDecoder*);
WMEDIAStatus wmediaInstanceCreateVideoEncoder(WMEDIAInstance, WMEDIAVideoEncoder*);
WMEDIAStatus wmediaInstanceCreateAudioEncoder(WMEDIAInstance, WMEDIAAudioEncoder*);
WMEDIAStatus wmediaInstanceCreateVideoFrame(WMEDIAInstance, const WMEDIAVideoFrameDescriptor*,
                                            const void* planes, size_t size, WMEDIAVideoFrame*);
WMEDIAStatus wmediaInstanceCreateAudioData(WMEDIAInstance, const WMEDIAAudioDataDescriptor*,
                                           const void* samples, size_t size, WMEDIAAudioData*);
WMEDIAStatus wmediaInstanceGetAudioOutputInfo(WMEDIAInstance, WMEDIAAudioOutputInfo*);
WMEDIAStatus wmediaInstanceCreateAudioOutput(WMEDIAInstance, const WMEDIAAudioOutputDescriptor*, WMEDIAAudioOutput*);

/* Video decoder (6); the audio decoder has the same six */
WMEDIAStatus wmediaVideoDecoderConfigure(WMEDIAVideoDecoder, const WMEDIAVideoDecoderConfig*, uint32_t* configSerial);
WMEDIAStatus wmediaVideoDecoderDecode(WMEDIAVideoDecoder, const WMEDIAChunk*);
WMEDIAStatus wmediaVideoDecoderDrain(WMEDIAVideoDecoder, uint64_t tag);
WMEDIAStatus wmediaVideoDecoderReset(WMEDIAVideoDecoder, uint32_t* epoch);
WMEDIAStatus wmediaVideoDecoderGetState(WMEDIAVideoDecoder, WMEDIADecoderState*);
void         wmediaVideoDecoderDestroy(WMEDIAVideoDecoder);

/* Video encoder (9). The audio encoder has the same nine names; its Configure
   takes a WMEDIAAudioEncoderConfig, its Encode takes (WMEDIAAudioData, cookie),
   and its SetRates takes a bitrate only. */
WMEDIAStatus wmediaVideoEncoderConfigure(WMEDIAVideoEncoder, const WMEDIAVideoEncoderConfig*, uint32_t* configSerial);
WMEDIAStatus wmediaVideoEncoderEncode(WMEDIAVideoEncoder, WMEDIAVideoFrame, const WMEDIAVideoEncodeOptions*);
WMEDIAStatus wmediaVideoEncoderSetRates(WMEDIAVideoEncoder, uint32_t bitrate, uint32_t framerateMilli);
WMEDIAStatus wmediaVideoEncoderReadChunk(WMEDIAVideoEncoder, uint64_t chunkSerial,
                                         void* buffer, size_t capacity, size_t* size);
WMEDIAStatus wmediaVideoEncoderGetDecoderConfig(WMEDIAVideoEncoder, uint32_t configSerial,
                                                void* description, size_t capacity, size_t* size);
WMEDIAStatus wmediaVideoEncoderDrain(WMEDIAVideoEncoder, uint64_t tag);
WMEDIAStatus wmediaVideoEncoderReset(WMEDIAVideoEncoder, uint32_t* epoch);
WMEDIAStatus wmediaVideoEncoderGetState(WMEDIAVideoEncoder, WMEDIAEncoderState*);
void         wmediaVideoEncoderDestroy(WMEDIAVideoEncoder);

/* Video frame (6) */
WMEDIAStatus wmediaVideoFrameGetInfo(WMEDIAVideoFrame, WMEDIAVideoFrameInfo*);
WMEDIAStatus wmediaVideoFrameClone(WMEDIAVideoFrame, WMEDIAVideoFrame* clone);
void         wmediaVideoFrameClose(WMEDIAVideoFrame);
WMEDIAStatus wmediaVideoFrameExport(WMEDIAVideoFrame, const WMEDIAExternalImageTarget* target,
                                    WMEDIAExternalImage* image);
WMEDIAStatus wmediaVideoFrameRequestPixels(WMEDIAVideoFrame, const WMEDIAVideoFrameCopyOptions*, uint64_t tag);
WMEDIAStatus wmediaVideoFrameCopyTo(WMEDIAVideoFrame, const WMEDIAVideoFrameCopyOptions*,
                                    void* buffer, size_t capacity, size_t* size,
                                    WMEDIAPlaneLayout* planes, uint32_t* planeCount);

/* Audio data (4) */
WMEDIAStatus wmediaAudioDataGetInfo(WMEDIAAudioData, WMEDIAAudioDataInfo*);
WMEDIAStatus wmediaAudioDataClone(WMEDIAAudioData, WMEDIAAudioData* clone);
WMEDIAStatus wmediaAudioDataCopyTo(WMEDIAAudioData, const WMEDIAAudioDataCopyOptions*,
                                   void* buffer, size_t capacity, size_t* size);
void         wmediaAudioDataClose(WMEDIAAudioData);

/* Audio output (8) */
WMEDIAStatus wmediaAudioOutputWrite(WMEDIAAudioOutput, const void* frames, size_t frameCount, size_t* written);
WMEDIAStatus wmediaAudioOutputWriteData(WMEDIAAudioOutput, WMEDIAAudioData, uint32_t frameOffset,
                                        uint32_t frameCount, uint32_t* written);
WMEDIAStatus wmediaAudioOutputGetPosition(WMEDIAAudioOutput, WMEDIAAudioPosition*);
WMEDIAStatus wmediaAudioOutputStart(WMEDIAAudioOutput);
WMEDIAStatus wmediaAudioOutputPause(WMEDIAAudioOutput);
WMEDIAStatus wmediaAudioOutputDiscard(WMEDIAAudioOutput, uint64_t* discardedFrames);
WMEDIAStatus wmediaAudioOutputSetVolume(WMEDIAAudioOutput, float gain);
void         wmediaAudioOutputDestroy(WMEDIAAudioOutput);
```

No byte-exact layout exists yet for this exact set. The starting text for
`spec/media.json` is spread over the panel: codecs, frames and records in
`panel/design-a.md §3-4`; `Export`, the device target and the input depth in
`panel/design-c.md §3.5, §3.7, §6.1`; the planes import and `WriteData` in
`panel/design-b.md §6.2, §3.7`; encoders in `panel/design-b.md §3.5`. Where
those differ from §3.3 to §7 here, this document wins, and the layouts are
fixed at M1.

### 3.3 The structs that carry the design

```c
typedef struct WMEDIAChunk {            /* one whole access unit, never partial */
    WMEDIAChainedStruct* nextInChain;   /* reserved: ChunkEncryption, must-understand */
    const void* data;
    size_t size;
    WMEDIAChunkFlags flags;             /* Key, DecodeOnly, HasDuration, Discontinuity */
    int64_t  timestamp;                 /* presentation time, microseconds */
    int64_t  decodeTimestamp;           /* for the reserved renderer; ignored by decoders */
    uint64_t duration;
    uint64_t cookie;                    /* returned on the output this chunk produces */
} WMEDIAChunk;

typedef struct WMEDIAVideoDecoderConfig {
    WMEDIAChainedStruct* nextInChain;
    WMEDIAStringView codec;             /* "avc1.640028", "vp09.00.40.08", "av01.0.08M.08" */
    const void* description;            /* avcC, hvcC, vpcC, av1C; NULL = in-band */
    size_t descriptionSize;
    uint32_t codedWidth, codedHeight;   /* an enforced bound, not a hint */
    WMEDIAColorSpace colorSpace;        /* H.273 code points */
    WMEDIAHardwarePreference hardware;  /* NoPreference, PreferHardware, PreferSoftware, RequireHardware */
    WMEDIAVideoDecoderFlags flags;      /* OptimizeForLatency */
    WMEDIAExternalImageTarget target;   /* the WebGPU device frames will go to; zero = none */
    uint32_t maxOpenFrames;             /* requested; the host states the real number */
    uint32_t maxPendingChunks;          /* requested input depth; the host states the real number */
} WMEDIAVideoDecoderConfig;

typedef struct WMEDIAAudioPosition {
    uint64_t framesWritten;             /* accepted since creation; never goes back */
    uint64_t framesPlayed;              /* of those, how many have been heard */
    uint64_t hostTime;                  /* ns on wmediaInstanceGetTime's clock, when that was true */
    uint64_t outputLatency;             /* ns, informative; already applied to framesPlayed */
    uint64_t underrunFrames;
    uint32_t underrunCount;
    WMEDIAAudioOutputState state;       /* Paused, Running, Blocked, Interrupted, NoDevice, Failed */
    uint32_t flags;                     /* Estimated, LatencyUnknown */
    uint32_t sampleRate, deviceSampleRate, bufferFrames, queuedFrames, deviceGeneration;
} WMEDIAAudioPosition;
```

```c
typedef struct WMEDIASupportQuery {
    WMEDIAChainedStruct* nextInChain;   /* reserved: key system, for DRM */
    WMEDIACodecKind kind;               /* video or audio, decode or encode */
    WMEDIAStringView codec;
    uint32_t codedWidth, codedHeight, framerateMilli, bitrate;
    uint32_t sampleRate, channelCount;
    WMEDIAColorSpace colorSpace;        /* an HDR query sets the transfer function */
    WMEDIAHardwarePreference hardware;
    WMEDIASupportUsage usage;           /* 0 = frames to the guest; renderer usages reserved */
    WMEDIAExternalImageTarget target;   /* "can frames reach this device without a copy?" */
} WMEDIASupportQuery;

/* The two names that cross to wasmer-webgpu. Neither header includes the other:
   webgpu_wasix.h defines WGPUWasixExternalImageTarget and WGPUWasixExternalImage
   with the same layout, identical by contract. All zero means none. */
typedef struct WMEDIAExternalImageTarget { uint64_t id[2]; } WMEDIAExternalImageTarget;
typedef struct WMEDIAExternalImage       { uint64_t id[2]; } WMEDIAExternalImage;
```

**Statuses.** `0x00` to `0x0D` are wasmer-gui's values and meanings
(`Unimplemented`, `Success`, `Error`, `Unsupported`, `InvalidArgument`,
`InvalidHandle`, `BufferTooSmall`, `Pending`, `Denied`, `LimitExceeded`,
`NotFound`, `Busy`, `Lost`, `Cancelled`). Media adds three: `WouldBlock =
0x100` (bounded input is full; a record says when to retry), `KeyRequired =
0x101` (the next chunk must be a key chunk; this one was not taken), and
`InvalidState = 0x102` (no usable configuration).

The rule for every enum a guest writes: zero is the default. Info structs the
guest only reads start with `nextInChain`, as gui's do, except the ones
embedded in records.

## 4. Codec semantics

What a guest can rely on, on every host. Where a host cannot give a guarantee
it says so with a feature bit; the headless host implements all of it and is
the oracle.

**Input.** One call per access unit, in container framing: length-prefixed NAL
units, whole VP9 superframes, whole AV1 temporal units. The host converts for
backends that want something else (a decoder MFT wants Annex B, VA-API wants
parsed headers). `description` bytes are handed to the backend as they are
where it takes them, but the host parses the parameter sets on every host:
the picture size, the colour description and the reorder depth cannot be left
to the platform (§9.1). The config's `codedWidth` and `codedHeight` are a
bound the host checks, never the size it trusts.

**Backpressure.** `Decode` copies the chunk and returns. It answers
`WouldBlock` when `pendingChunks` (accepted, not yet handed to the backend)
reaches the depth the host stated. After a `WouldBlock`, `DecoderWritable`
arrives with no further call. If the decoder is stalled on its frame budget,
`DecoderStalled` is queued first and `DecoderWritable` follows once the guest
has closed a frame. `DecoderInterrupted` or `DecoderError` take its place
when the session or the configuration is gone. The count is defined on what a
browser can observe (`decodeQueueSize`), not on outputs (`panel/judge-abi`,
A major).

**Output order.** Presentation order, always. The host reorders: VideoToolbox
and the stateless Linux APIs emit decode order (`apple §2.3`) [V].

**Frame budget.** The host states `maxOpenFrames` in `DecoderConfigured`. A
frame is open from the moment its record is queued until its last handle is
closed. A backing the GPU still reads after that is charged to a separate
per-scope cap (§6.1), not to the decoder, so the counters depend only on
guest calls and the headless host can reproduce them. The host stops feeding its
backend when open frames plus chunks in flight (handed to the backend, with
no output or drop yet) reach the budget, so frames that arrive after it stops
still fit, and queues `DecoderStalled`. A frame the guest keeps for a paused
picture counts, so the budget is never below the reorder depth plus the
chunks in flight plus two. It never stalls silently, which is what a browser decoder does when frames are not closed
(`webcodecs §3.4`) [V]. What the number means differs by backend.
VideoToolbox has no fixed pool: it allocated a new surface for every frame
held, about 3 GB for 240 held 4K frames, with no stall (§9.1), so there the
budget is a memory cap. Browser, MFT and VA-API pools are unknown (gate 7). Prior art offers small
numbers and no theory: Emscripten has no notion of a frame budget at all,
and the ports that use browser decoders bound by small counts (Nauta's own
Emscripten build held 12 video and 24 audio units, queued plus held; others
use 1 to 32) (`emscripten/video-frames`, `emscripten/nauta-emscripten`).

**Drain and reset.** The two stream operations are named `Drain` and `Reset`,
never "flush". `Drain` completes every pending output, then one record with
the tag. A key chunk is required next. `Reset` is immediate: it drops pending
input, bumps the decoder's *epoch*, and the host removes and closes output
records the guest has not polled. Every record carries the epoch of the work
that produced it, so nothing stale is mistaken for new.

`Reset` keeps the configuration, which WebCodecs does not: a seek must not
recreate a platform session. In a browser that costs a `reset()` then a
`configure()`; whether that is slow is gate 6.

**Reconfigure.** `Configure` on a live decoder is an ordered message and
returns a `configSerial` that `DecoderConfigured` and every later output
carry. Chunks accepted before it finish under the old configuration and their
frames stay valid. From the moment `Configure` returns, `Decode` is accepted
and answers `KeyRequired` until a key chunk is given; that chunk and all
after it belong to the new configuration. If the configuration is then
rejected, the host queues `DecoderError` with that serial and reports the
chunks accepted behind it as dropped; the decoder is unconfigured. `Reset`
keeps the last configuration submitted, applied or not. This is the MSE
quality switch.

**Destroy, close and reset with work pending.** `Reset` removes unread output
records of older epochs and closes their handles; a pending `Drain` completes
with status `Cancelled`. Destroying a codec does the same and queues nothing
more for it. Frames and audio data the guest already holds stay valid until
it closes them or the instance is destroyed.

**Decode-only.** A chunk flagged `DecodeOnly` is decoded and produces no
output. It maps to `kVTDecodeFrame_DoNotOutputFrame`; a browser host drops the
frame itself.

**Failure is ordinary.** Three records of rising severity, and none destroys
the handle:

| Record | Meaning | What the guest does |
|---|---|---|
| `ChunkDropped` | One chunk could not be decoded. Carries its cookie. Only on hosts with feature `DroppedChunkErrors`. | Nothing; `Decode` may answer `KeyRequired` until the next key chunk. |
| `DecoderInterrupted` | The session is gone: sleep and wake, reclaimed by the system, device lost, a fall back to another decoder class, or (reason `DataError`) a bad chunk on a host that cannot skip one. A browser is such a host: WebCodecs closes the decoder on any decode error. Configuration kept, new epoch, key chunk required. | Feed from the last key chunk, with `DecodeOnly` up to the current time. |
| `DecoderError` | The configuration is no longer usable. Decoder is unconfigured. | `Configure` again, possibly with a software preference. |

After an interruption the host recreates the session lazily, at the next key
chunk, so a hidden tab cannot loop create-and-lose. `Decode` answers
`KeyRequired` synchronously until then.

**Capabilities.** `GetSupport` is synchronous, because WebCore's
`canPlayType` and `isTypeSupported` are. It reads a cache the host fills at
instance creation where it can enumerate (native), and by
`RequestSupport` where it must ask (a browser answers by promise). The answer
is a class (`None`, `Hardware`, `Software`, `Unknown`), tri-state `smooth` and
`powerEfficient`, whether frames can be exported to the target device without
a copy, and an instance-limit hint. The rules:

- An answer is never more optimistic than what `Configure` will do.
- `Unknown` is legal, and is never upgraded to a guess.
- The match rule for a cache miss is part of the spec: same codec string, the
  smallest probed size and rate that covers the query; `Pending` only for a
  codec string never seen. The set of strings worth warming comes from a trace
  of what sites really ask (gate 5).
- A failed `Configure` downgrades the answer for that decoder object only.
  Stream content never changes a host-wide answer (`panel/judge-risk`, C
  major).

**Encoders** mirror decoders. `Encode` takes a frame handle and per-frame
options (key frame, quantizer). Output is an `EncodedChunkOutput` record with
a serial, flags, timestamps and size; `ReadChunk` copies the bytes and
releases them. `SetRates` changes the bitrate without a drain or a key frame,
which conferencing needs; its frame rate is a hint, because rate control
follows the frames' timestamps (§9.1). `EncoderConfigChanged` announces new
`description` bytes, read with `GetDecoderConfig`, and carries the colour
space, HDR metadata and alpha flag.

Encoders are bounded the same way as decoders. `Encode` answers `WouldBlock`
when pending frames reach the stated depth, and `EncoderWritable` follows. A
chunk is unread from its record until `ReadChunk` succeeds; at the stated
number of unread chunks, or the scope's unread-byte limit, the encoder stops
and queues `EncoderStalled`. A frame may yield no chunk at all (a
rate-control drop): the guest never waits for one chunk per frame, and
`DrainCompleted` still follows every chunk that will come.

**Read-back.** `CopyTo` is the fallback path, not the normal one. Where the
host can copy inside the call it does (feature `VideoFrameCopyToSync`).
Otherwise `CopyTo` answers `Pending`, `RequestPixels` stages the pixels in
host memory, and a later `CopyTo` copies them out. The host never writes
guest memory after a call returned: a browser's `VideoFrame.copyTo` is a
promise that cannot be cancelled (`panel/judge-abi`, C blocker).

## 5. Events

Same record format as wasmer-gui: 8-aligned, self-sized, a 32-byte header,
at most 8192 bytes. The header adds the source handle, its epoch and its
`configSerial`.

"Owed" below means the record is never dropped. What bounds each kind:
outputs are bounded by the frame budget (an unread record counts as open);
completions and `ChunkDropped` reserve their slot when the call that causes
them is accepted, which answers `LimitExceeded` when none is free;
host-initiated records (`DecoderInterrupted`, the two errors,
`EncoderConfigChanged`) have one reserved slot per object, since a second one
cannot occur before the guest has acted on the first.

| Record | Kind | Carries |
|---|---|---|
| `SupportAnswered` | owed | tag; then read with `GetSupport` |
| `CapabilitiesChanged` | mailbox | capability generation |
| `DecoderConfigured` | owed | support class in use, `maxOpenFrames`, `maxPendingChunks`, reorder depth |
| `EncoderConfigured` | owed | support class in use, pending-frame depth, unread-chunk limit |
| `VideoFrameOutput` | owed | frame handle, and the whole `WMEDIAVideoFrameInfo` |
| `AudioDataOutput` | owed | data handle, and the whole `WMEDIAAudioDataInfo` |
| `EncodedChunkOutput` | owed | chunk serial, flags, timestamps, size, cookie |
| `EncoderConfigChanged` | owed | `configSerial`, colour space, HDR metadata, alpha |
| `ChunkDropped` | owed | cookie, error class |
| `DecoderInterrupted` | owed | reason: SessionLost, Reclaimed, DeviceLost, Fallback, DataError |
| `DecoderError` / `EncoderError` | owed | error class |
| `DecoderWritable` / `DecoderStalled` | mailbox | pending chunks, open frames |
| `EncoderWritable` / `EncoderStalled` | mailbox | pending frames, unread chunks |
| `DrainCompleted`, `PixelsReady` | owed | tag, status |
| `AudioOutputStateChanged` | mailbox | state, device generation |
| `AudioOutputWritable` | mailbox | free frames |
| `EventsLost` | defined | never produced in v0 |

**Ordering.** Records of one object arrive in the order their work was
submitted. Across objects only timestamps order them.

**Delivered** means `PollEvents` copied the record out. Until then a frame
named by an unread record belongs to the host, counts as open, and is closed
by a `Reset`.

**One wait point.** A media record ends a `wguiInstanceWaitEvents` with
reason `Woken`, as WebGPU events do today: the embedder wires wasmer-media's
waker into `GuiCtx::event_waker` (`siblings §3`) [V]. `WMEDIAInstanceInfo`
says whether that wiring exists and whether the clock is the WASI monotonic
clock. A guest with no window waits in `wmediaInstanceWaitEvents`. One
request to wasmer-gui follows from this: its waker ends the wait of every
guest of the context, and media produces on the order of a hundred records a
second, so it should gain a waker scoped to one guest.

## 6. From a frame to the screen

### 6.1 The contract with wasmer-webgpu

Neither host reads the other's handles. The only thing that crosses is an
unguessable name, as with wasmer-gui's surface selector today
(`siblings §6`) [V].

1. The guest asks wasmer-webgpu for its device's **target**:
   `wgpuWasixDeviceGetExternalImageTarget(device, &target)`, a 128-bit id that
   also tells the media host which adapter, and in a browser which worker, the
   frames are for.
2. The guest passes the target in the decoder configuration, so the decoder
   can sit on the right adapter and the support answer can say whether export
   is free.
3. For a frame it wants to draw, the guest calls
   `wmediaVideoFrameExport(frame, &target, &image)`. The result is a 128-bit
   **external image** id. An export lives until its frame's last handle is
   closed; a second `Export` of the same frame and target returns the same
   id; the id may be used for any number of copies while it lives. Closing a
   frame whose export was never used cancels it.
4. The guest hands the id to wasmer-webgpu, in one of two forms.

| Form | Import | Hosts | Cost |
|---|---|---|---|
| Copy | `wgpuWasixQueueCopyExternalImageToTexture(queue, source, dest, size)` | all | one GPU blit; the host converts YUV to RGB, crops, rotates. No CPU copy where the frame is already on the GPU (in a browser: [I] until gate 2); one upload where it is in host memory |
| Planes | `wgpuWasixDeviceImportExternalImagePlanes(device, image, &planes)` | native, by feature | no copy: up to three plane textures, a YUV-to-RGB matrix, the visible rectangle |
| External texture | reserved | later; a browser host could today (Dawn's Emscripten bindings import one from a `VideoFrame`), but there is no consumer yet | `texture_external` in WGSL |

The **copy** form is the only one both hosts can implement today: in a browser
it is `copyExternalImageToTexture` with a `VideoFrame`, which wasmer-webgpu's
JS host already wraps for embedders (`siblings §6`) [V].

The **planes** form is the one Nauta's renderer wants natively. Skia Graphite
samples Y and UV textures and converts in its own shader today; an RGBA copy
would add a GPU pass and hide the YUV from it (`panel/judge-perf`, A major).
Browsers never expose planes, so this form is native only.

**Lifetime.** The image holds its backing (the IOSurface, the texture, the
`VideoFrame`) for as long as the GPU can still read it, not until the guest
closes the frame. The two forms differ, and the macOS probes showed why
(§9.1):

- *Copy:* the host does the sampling, so wasmer-webgpu drops the reference
  when the submission that did the blit has completed.
- *Planes:* the guest holds textures it can bind again at any time, so the
  backing is held until wgpu has dropped its last reference to the imported
  texture: after the guest has released the texture, its views and its bind
  groups, the GPU has finished, and the device has next been polled.
  Completion of a submission is not a safe signal, and neither is the guest's
  destroy call.

Backings the GPU still reads are charged to a per-scope cap on GPU-pinned
frames, not to the decoder's budget; at that cap `Export` and the import
answer `LimitExceeded`. A guest that stops polling its device pins surfaces.
The guest never states plane sizes or formats; the host derives them from the
frame.

**In a browser the copy waits, and how depends on who owns the device.**
`copyExternalImageToTexture` itself is synchronous. What takes time is the
`VideoFrame` reaching the worker that holds the `GPUDevice`.

- *Stock wasmer-webgpu:* the device lives in the guest's own worker. The
  frame that `Export` posted arrives only when that worker's event loop
  turns, so the import must suspend (JSPI) until it has.
- *Nauta in the tab:* the device lives in a separate GPU-owner worker, and
  has done for every in-tab launch since 2026-11-04
  (`tools/wasix/browser-page/engine-worker-factory.js:6`) [V]. No WebGPU
  import uses JSPI there: the guest blocks in `Atomics.wait` for a round trip
  through the owner's command queue. So page script can draw video
  (`drawImage(video)`, `texImage2D(video)`) without suspending under a live
  JavaScript frame, which Nauta's NAPI build may not do. That is the reason
  the owner became the default, for WebGL.

"Does not suspend" is not "does not wait". The round trip queues behind every
other GPU command of the guest, and such waits measured about 7 ms a frame on
an ordinary page (`docs/research/wasix-emscripten-performance-independent-2026-11-04.md`)
[V]. Nothing yet orders a frame's arrival at the owner before the copy that
names it. Both are what gate 2 measures.

### 6.2 What wasmer-webgpu must gain

- The three imports above and their structs, with feature names in the WASIX
  vendor range, and a way for wasmer-media to resolve a target id to an
  adapter and, in a browser, to a worker.
- Handles for imported plane textures that survive per-frame use.
  wasmer-webgpu's handle generation is 8 bits (`siblings §2`) [V], so a slot
  reused for every shown frame wraps within seconds. Either the import
  returns pooled handles, one set per decoder surface, or the table widens.
- A public Rust trait beside `SurfaceProvider`:
  `ExternalImageProvider { open(id, target) -> Option<Arc<dyn ExternalImage>> }`,
  with backings `IoSurface`, `DxgiSharedHandle`, `DmaBuf` and `CpuPlanes`.
  wasmer-media implements it behind a `webgpu` cargo feature. Every backing is
  something that also crosses a process boundary, so decoding can later move
  to a helper process without an ABI change.
- Natively, a per-device blit pipeline for the copy form, and plane textures
  built over the backing for the planes form.
- In the JS host, the embedder-only `copyExternalImage` becomes the body of
  the import, with an id-to-`VideoFrame` map held in a closure, never on
  `globalThis`, since with a guest-owned device page script runs in the
  worker that holds it (`panel/judge-risk`, B major).
- In Nauta's shared GPU owner, which is a Nauta-only patch on wasmer-webgpu
  and not upstream, the same thing is new work: today its image copy accepts
  only an `ImageBitmap` cloned through the guest's worker, closes it after
  one copy, drops the copy options, and reports success without waiting for
  the result (`tools/wasix/browser-page/shared-gpu-owner.js:138-145`) [V].
  It has no way in for a media worker and no test. Media needs a frame
  registry keyed by the 128-bit id, a port from the media worker, a copy
  command with a real result, and a cap on pinned frames.

wasmer-webgpu refuses to instantiate a guest that imports a function it does
not know (`siblings §1`) [V]. So these three imports either couple the two
projects' releases, or go in a separate, leniently stubbed module. A lenient
module only helps from its second release on: a wasmer-webgpu that predates
the module serves nothing under its name, and the guest still does not start.
(Owner decision 4.)

### 6.3 Per host

| Host | First path | Target path | Proven? |
|---|---|---|---|
| Chrome, in tab | copy form: `VideoFrame` to the device's worker, one GPU blit | same | Each piece exists on macOS and Windows [V]; on Linux only from Chrome 144 on recent Intel GPUs (`webcodecs §5.4`) [V]. The hop between workers and its cost are not measured (gate 2) |
| macOS | planes in host memory through the existing staged upload | planes form over the decoder's IOSurface | Run end to end on wgpu 29.0.4, pixel-checked, on one machine (§9.1) |
| Windows | CPU planes | D3D11 NV12 copied once on the GPU into a shareable texture opened on D3D12 | Not run. wgpu-hal has no fence or keyed-mutex support (`windows §6`) (gate 9) |
| Linux | CPU planes | dmabuf planes as single-plane Vulkan textures | Blocked: wasmer-webgpu pins wgpu 29, which cannot import a dmabuf (`linux-android-software §1`) [V] |

The CPU-planes path is the floor on every native host, so the first version
never depends on an unproven import chain.

### 6.4 Pacing

No media call waits for vsync. The guest picks a frame at each
`WindowRedrawRequested`, comparing frame timestamps with the audio position.
For that, wasmer-gui should add a predicted present time and the refresh
interval to its redraw record (16 more bytes, behind a feature;
`output-sync §5`). On a browser host both can only be estimates, from the
animation-frame time and measured intervals, and are flagged so: no browser
API gives a present time or a refresh rate, and Emscripten exposes neither
(`emscripten/video-frames`) [V].

A hidden surface gets no redraw records. So a guest releases frames by its
clock, not only at a redraw; otherwise it holds its whole budget while
hidden and releases a burst on return. A video decoder stalled at its budget
while hidden is expected, and audio continues.

## 7. Audio output and the clock

**Push, into a host ring.** The guest writes interleaved f32 PCM, or hands a
decoded `WMEDIAAudioData` straight to the ring with `WriteData`, so decoded
sound never enters guest memory; a block whose rate or channel count differs
from the stream's (HE-AAC doubles its rate) is converted by the host. The
host's real-time callback (CoreAudio,
WASAPI, an AudioWorklet) drains the ring. `Write` is partial and never blocks.
`AudioOutputWritable` is paced by ring consumption, not by timers. The
descriptor carries the ring length and a writable threshold (the free space
at which `AudioOutputWritable` is queued; zero means half the ring), and the
output info states the smallest and largest ring the host gives. With a small
ring and a low threshold the pump thread is driven by device consumption,
which is as close to a pull as this API gets. The ring has one consumer and
no lock on that side; the host serialises producers.

Creating, starting and pausing a stream never wait for the page thread: the
calls post and return, and the stream's real rate, ring size and any failure
arrive in the first `AudioOutputStateChanged`.

**The clock is one snapshot.** `GetPosition` returns how many of the guest's
frames have been *heard*, the host time at which that was true, and the
latency. "Heard" is fixed in the ABI: a backend that only knows "handed to the
device" subtracts its latency first. Silence played for an underrun does not
advance the count, so after an underrun content resumes late by the length of
the gap; a guest that must stay on wall time drops that much before writing.
The guest runs an audio-master clock from two snapshots.
`hostTime` is converted into the guest's clock when the snapshot is taken:
the platform's audio time base and the guest's monotonic clock are different
clocks that drift (§9.1).

In a browser the snapshot has two writers. The worklet knows frames (it has
no monotonic clock at all); only the page thread knows time, from
`getOutputTimestamp()` and `outputLatency`. Each publishes its half with a
sequence counter and `GetPosition` combines them. The time half goes stale
while the page thread is busy or the tab is hidden, and the snapshot is
flagged `Estimated` past a host-stated age. Page, worker and worklet do not
share a `performance.now()` origin, so every conversion adds
`performance.timeOrigin`. And at the pinned Wasmer SDK the guest's WASI
clocks in the tab are wall time with a stated 10 ms resolution
(`emscripten/threads-realtime`, skeptic's check of `wasix/src/syscalls/wasm.rs`)
[V], so `wmediaInstanceGetTime` in the tab is defined as the page's
`performance.timeOrigin + performance.now()`, not as whatever
`clock_time_get` returns, until the SDK's clock is fixed.

**Rates.** A stream opens at the device's preferred rate, or at its own with
the host resampling. The host never changes the hardware device's rate; that
rules out cpal's CoreAudio backend on macOS, which does (`apple §7`) [V].

**States the guest must see.** `Blocked` is first-class: a browser's
`AudioContext` stays suspended until a user gesture, so `Start` can leave the
stream blocked and `play()` can reject, while the guest runs its clock from
monotonic time. The output info has a `GestureRequired` flag, so a guest
knows before `Start`. The page half resumes the context inside every
activation event (keydown, mousedown, pointerup, touchend), at `Start` when
the page has already been interacted with, and when the context leaves the
running state while a stream wants to play. While `Blocked` or `Interrupted`
the ring is not drained: `Write` accepts frames until it is full and then
writes none, no `AudioOutputWritable` is queued, and the position stands
still. The change to `Running` is a record; a guest whose clock moved on
calls `Discard` first, or the first sound is stale. A guest browser turns
`Blocked` into a rejected `play()`, never into a media error. Device changes
bump a generation and the stream follows the default device.

None of this exists in Emscripten's audio libraries: no one of the four
reports autoplay blocking to the program, and no code in its tree reads
`outputLatency` or `getOutputTimestamp` (`emscripten/audio-libs`) [V]. The
position clock and the `Blocked` state are additions over that prior art,
not copies of it.

**Hidden tab.** The audio path uses no timer and no animation frame: the
worklet drains, wakes the pump and publishes frame counts as when visible.
Only the clock's time half ages.

**Surviving a busy guest.** Nauta's native browser measured main-thread stalls of 0.44 to
0.99 s on YouTube (`docs/plans/youtube-playback.md`). The ring length and the
decoder input depth are requestable up to a host limit for this reason, and
the audio pump belongs on a guest thread that is not the main one. Whether
that is enough, or sound needs a host-side link from an audio decoder to an
output so no guest thread is involved, is measured in gate 3 before the audio
structs freeze. The default ring is set from gate 3's longest gap between
writes, not from a fixed lookahead: the Emscripten build scheduled audio
180 ms ahead, a third of the measured stalls, and in one YouTube run at
least 32 of 256 audio packets were never played
(`emscripten/nauta-emscripten`) [V].

**Not in v0:** audio capture (so an SDL3 driver reports no recording
support), device selection, more than two channels, and playback at a
rate other than 1 with pitch preserved (YouTube's speed control). The last is
reserved as feature `AudioOutputTimeStretch`. (Owner decision 9.)

## 8. The reserved second tier

Designed in full in `panel/design-b.md §3.8, §11`. Summary of what is
reserved, and why it waits.

**What it is.** A `Renderer` the guest feeds the same `WMEDIAChunk`s. The host
owns decode, the timeline and presentation. Its primitive is Apple's
synchronizer's: `SetRate(rate, mediaTime, hostTime)`. Two video targets:

- *Frames*: the guest asks, at each redraw, for the frame the host chose.
- *Layer*: the host composites the video under the guest's surface, in a
  rectangle of a wasmer-gui window. The guest draws a transparent hole. It
  loses rotation, filters, opacity and read-back for that element.

**What only it can do.** DRM, where hardware paths never give clear frames to
the application (`mse-eme-sites §4`) [V]. Picture in Picture. Overlay-plane
power use. Video and sound that continue while every guest thread is busy.
Android's surface-bound decoders. Not AirPlay or HDR tone mapping on macOS:
the SDK headers say AirPlay routing there belongs to `AVPlayer`, and that an
application's own Metal layer can be tone mapped (read, not probed; §9.1).

**Why it waits.** One contract would be implemented by a generic
synchronizer, by AVFoundation, and by a real `<video>` with `MediaSource`
fed re-muxed fMP4. Those cannot agree on stall, seek and frame-timing
behaviour without a conformance suite per backend, and the layer needs
composition work in wasmer-gui and wasmer-webgpu on four platforms, none of
it tried (`panel/judge-abi` B blocker, `panel/judge-perf` B blocker). Its
power benefit is unmeasured on every host.

**How v0 stays compatible.** Tier 2 ships as its own module
(`wasmer_media_renderer_v0`) that reuses tier 1's chunk, config, frame,
support-query and event types. Three things are in v0 for its sake:
`decodeTimestamp` and `Discontinuity` on the chunk, a `usage` field in the
support query, and frames that may be `Opaque` (neither readable nor
exportable).

A host media element, wherever tier 2 uses one, is given only bytes the
guest fetched, never a URL: the guest's network stack and cookies stay the
only path to the network.

**DRM** needs, on top of the layer: a `ChunkEncryption` chained struct
(reserved now with the must-understand bit, so a v0 host rejects it instead
of decoding ciphertext), and EME-shaped key-session objects. YouTube, Shorts,
TikTok, Twitch, X, Instagram and Vimeo need none of this for ordinary
content; Netflix-class services cannot work without it
(`mse-eme-sites §5`) [V for the first list's MSE use, I for site details].

## 9. Hosts

### 9.1 macOS: VideoToolbox and AudioToolbox

The APIs this backend will call were checked by running probes. `videotoolbox/`
holds five reports (`surface`, `decode`, `encode`, `zero-copy`, `audio-sync`)
with 43 probe programs, each rebuilt and re-run by an independent verifier
whose corrections are appended to the report and override it. [R] below means
observed in a probe and reproduced, or first observed, by the verifier.
Everything [R] holds for one machine, macOS 27.0 on an M5 Max, and for
nothing else until repeated. The streams were synthetic, made by the same
machine's encoder.

**What VideoToolbox gives, and what the host must add.** The WebCodecs shape
fits `VTDecompressionSession`, but the fit is looser than the header suggests:

| Topic | Observed [R] | Consequence for the host |
|---|---|---|
| Output order | No flag combination gives presentation order, on hardware or software, H.264 or HEVC. `EnableTemporalProcessing` changes nothing. | The host reorders, with the depth taken from the SPS. It never sets that flag. |
| `description` | Raw `avcC` and `hvcC` as extension atoms decode bit-identically to the parameter-set path. But the output is cropped or padded to the *declared* size, and colour tags come from the description's extensions or a size-based guess, not from the bitstream. | Pass the bytes through, and still parse the parameter sets: for the true picture size, the VUI colour and the reorder depth. |
| Pixel format | With none requested, 10-bit streams arrive packed or lossless-compressed. | Always request the native biplanar format for the bit depth. Convert only on demand. |
| Creation | `VTDecompressionSessionCreate` succeeds for configurations that then fail on the first frame. | A capability answer is the host's own table plus a trial session; `Configure` success is provisional until the first output. |
| Errors | Bad data is `-12909` on every chunk until the next key frame. Hardware H.264 can return status 0 with a wrong picture when a reference is missing. Software H.264 does not recover. | The host enforces key-frame-first itself and maps codes per codec and decoder kind, with a default arm. |
| Threads | Hardware `DecodeFrame` blocks with at most 4 frames in flight. Callbacks arrive on a VideoToolbox queue while the decoder's helper process is alive, and on the calling thread once it has died. | One host thread per decoder; the callback only enqueues and takes no lock the decode or teardown path holds. |
| Frame pool | None fixed: a new surface is allocated for every frame held (240 held 4K frames, about 3 GB, no stall). | The frame budget is the host's own memory cap. |
| Limits | 64 concurrent 4K hardware sessions in one process opened with no error. The hardware accepted a 16384x16384 H.264 stream (about 400 MB a frame). | Limit by decoded pixel rate and by the host's own size caps. No session-count error appeared here; the SDK defines one (`kVTVideoDecoderNotAvailableNowErr`), so the host still maps it. |
| Software | Forbidding hardware works for H.264 and HEVC. For VP9 and AV1 it failed (`-12906`) on this machine, which has the hardware. | Whether a Mac without that hardware gets a software decoder is untested; until it is, "prefer software" for VP9 or AV1 is answered `None`. |

**Codecs.** H.264 and HEVC (also with alpha) decoded here in hardware and in
software. VP9 reads as unsupported until
`VTRegisterSupplementalVideoDecoderIfAvailable('vp09')` is called once [R].
AV1 decoded with hardware here; through public API it is expected to be
hardware-only, on M3-class chips and later (`apple §2.7`) [I]. No VP8.

**Cost.** Hardware decode at 60 fps took about 4 to 7% of one core. The first
session in a process took 54 to 74 ms (the helper starts), later ones a few
milliseconds, so the host warms up at start. A reconfiguration is a drain and
a new session: on the order of 10 ms at 1080p. Treat every absolute time as
good to a factor of two; only hardware frame rates reproduced closely.

**Where decoders run.** Every decoder tried (hardware and software H.264 and
HEVC, VP9, AV1) ran in a per-client `VTDecoderXPCService` [R]. That nothing
in the caller reads the sample is not established: the caller still spent
about 0.3 ms of CPU per frame in VideoToolbox and CoreMedia code that was not
examined, and a sandboxed, hardened or entitled host was not tried. Besides
its own parameter-set parsing, the host is exposed to CoreMedia's. That a
strict embedder policy costs nothing for video on macOS is likely [I], to be
confirmed in the real launcher. When the helper was killed, the next call
blocked for about 10 s, outstanding frames came back as dropped, and the same
session decoded again on a new helper [R, verifier]. So sessions are disposed
on a thread that may block, behind a watchdog. Real sleep and wake could not
be provoked; the classes for `kVTInvalidSessionErr` remain inferred.

**Frames to the GPU: the import chain works.** A hardware-decoded frame
(H.264 8-bit and HEVC 10-bit) was imported as one `MTLTexture` per IOSurface
plane on wgpu's own Metal device, wrapped with `texture_from_raw` and
`create_texture_from_hal`, and sampled in WGSL: planes byte-identical to the
CPU-locked planes, rendered RGB within half a code value, no validation
errors, on **wgpu 29.0.4, the version wasmer-webgpu pins** [R]. No wgpu
change is needed. What it taught:

- **Lifetime is the trap.** An `MTLTexture` keeps the IOSurface's memory alive
  but not its content: the decoder reused a surface a live texture was
  sampling, and the picture changed underneath it [R]. The host must hold an
  IOSurface use count until wgpu drops the texture.
- `on_submitted_work_done` is **not** a safe release signal for imported
  planes: a guest can keep a bind group and draw again [R].
- The guest must never supply plane sizes or formats. Neither Metal nor wgpu
  validates them against the surface [R]. The host derives them from the
  buffer.
- wgpu's `ExternalTexture` also works on Metal, including with 10-bit planes.
  A single NV12 texture with plane views does not exist on Metal.
- 10-bit import needs 16-bit normalized formats enabled on the device at
  creation, which changes what guests may create: a wasmer-webgpu decision.
- Importing costs microseconds a frame; uploading both planes cost about
  0.4 ms at 1080p and 1.2 ms at 2160p. **The saving at 1080p60 is a few
  points of a core, not the gap to Chrome.** It grows with resolution.

**Read-back.** `VTPixelTransferSession` converts and scales straight into
caller memory, so `CopyTo` is synchronous on this host.

**Encode.** H.264, HEVC and HEVC with alpha. No usable AV1, VP8 or VP9
encoder. Each codec has three encoder families with different abilities, so
the host picks one at `Configure` and answers `Unsupported` for combinations
that span them [R]:

| WebCodecs option | Ordinary hardware | Software | Low-latency |
|---|---|---|---|
| per-frame quantizer | no | no | yes |
| `L1T2` | no | no | yes (`L1T3`: nowhere) |
| constant bitrate | accepted, but overshot a changing clip by 14-17% | no | no |
| B-frames | yes | yes | no |

Bitrate changes mid-session with no key frame, which is what `SetRates`
needs [R]. A frame-rate change is accepted but does nothing by itself: rate
control follows the frames' timestamps [R, verifier]. The `avcC` / `hvcC`
record is available verbatim for `GetDecoderConfig` [R]. A decoder given only
that record through VideoToolbox's atom path mislabels colour and drops
alpha, although both are in the record's parameter sets, and HDR mastering
metadata is in no bitstream structure; so `EncoderConfigChanged` carries all
three. VideoToolbox
silently rescales a frame of the wrong size and accepts out-of-order
timestamps; the host validates both. `EncodeFrame` blocks at 4 to 17 frames
in flight: it is called from a host thread.

**Audio decode.** `AudioConverter` decoded AAC-LC, HE-AAC, Opus, FLAC, ALAC
and MP3 from a plain process, with no manual component registration [R]. The
host translates each `description`: an `AudioSpecificConfig` must be wrapped
in an `ES_Descriptor`, FLAC wants a whole `dfLa` box, Opus takes `OpusHead`.
Decoders do not trim priming themselves, and an Opus decoder left at its
defaults silently drops 120 frames, so the host always sets the trim. A chunk
does not always yield one block (HE-AAC holds 962 frames back), so `Drain`
collects a tail.

**Audio output and the clock.** Our own default-output audio unit, with a
host resampler. The render callback's host time is the callback's entry plus
one buffer and the safety offset; device and stream latency come on top:
about 16 ms on the built-in output and 160 ms on a Bluetooth device, on the
same machine [R]. The guest's WASI monotonic clock is `CLOCK_MONOTONIC` plus
an offset the guest can set, and it drifts about 5 ppm against the audio
clock's time base, so the host converts each position snapshot at the moment
it is taken. An exact one-time conversion is not possible.

**The presentation objects** (for §8). `AVSampleBufferVideoRenderer` cannot be
driven bare through AVFoundation: it needs an `AVSampleBufferDisplayLayer` in
a window's layer tree [R]. FairPlay keys attach per sample. On macOS this
tier does not give AirPlay, and system HDR tone mapping is also available to
an application's own Metal layer, so neither is a reason for tier 2 here.

**Stays out of the API:** the frame processors (super resolution, frame
interpolation and the rest), multi-pass encoding, and the professional codec
registration, whose header advises against it for network-facing use.

### 9.2 Browser

The hypothesis, to be tested before the spec (gates 1 and 2):

```
 page thread          AudioContext, AudioWorklet, canvases, gestures
 media worker         every VideoDecoder / AudioDecoder and its frames;
 (host-owned,         its event loop is always free
  runs no guest)
 guest worker(s)      the guest; may sit in Atomics.wait
 device owner         the GPUDevice: the guest's worker in stock
                      wasmer-webgpu; a separate GPU-owner worker in Nauta
 shared memory        tables, the event queue and chunk rings (Rust, inside
                      the SDK module, as wasmer-gui does)
 PCM rings            one fixed-length SharedArrayBuffer per stream
```

- WebCodecs callbacks are event-loop tasks, so they cannot run in a worker
  that is blocked. The decoders therefore live in a worker that runs no guest,
  and records reach the guest through shared memory and `Atomics.notify`, the
  way wasmer-gui delivers input (`siblings §3`) [V for gui; I for media].
- With that, decode, events and audio need no JSPI. Whether the WebGPU copy
  does depends on who owns the device (§6.1): stock wasmer-webgpu requires
  JSPI; Nauta's GPU owner does not use it.
- The owner's event loop is not simply free: every guest GPU call waits on
  it. Putting decoders inside it would put WebCodecs output tasks on that
  same loop. But it would also make the copy a same-thread call with no hop
  at all, and that is the one arrangement known to work: Nauta's Emscripten
  build had the decoder, the device and the engine in one worker, and
  reached the GPU with no CPU copy from 2026-10-08 (functionally verified,
  never timed) (`emscripten/nauta-emscripten`) [V]. The move to WASIX lost
  that path, because decoder and device ended up in different workers.
  Gate 2 decides between the two; neither is favoured.
- `wmediaVideoFrameExport` posts the `VideoFrame` to the worker that owns the
  target device. It names the device, so it is correct for the first frame,
  for two devices and after a device is replaced.
- Audio: a page half (the `AudioContext`, the worklet,
  `getOutputTimestamp`) and a ring in a `SharedArrayBuffer`, which the
  COOP/COEP headers Nauta already needs make available. The details come
  from how Emscripten does it and where it had trouble
  (`emscripten/audio-worklet`, `emscripten/threads-realtime`):
  - Each PCM ring, with its indices and counters, is its own fixed-length
    buffer handed to the stream's worklet node. The worklet never holds a
    view of the SDK's memory, which can grow; Emscripten's worklet, living
    in such a memory, re-checks its views on the real-time thread on every
    block. A longer ring is a new ring.
  - One `AudioContext` per page at the device rate, one worklet node per
    stream with its channel count stated. The page half creates the media
    worker, the context and the worklet module at load; no import creates
    one.
  - The worklet module is plain JavaScript with no imports. A worklet has
    no `performance.now`, timers, `TextDecoder` or `fetch`. It drains
    whatever block size it is given (128 frames is a default, not a
    constant), writes zeros on underrun, and ends after `Destroy`.
  - The "writable" wake goes from the worklet to the guest without the page
    thread. Gate 3 picks between a direct `Atomics.notify` and a relay
    through the media worker.
  - `WriteData` needs decoded PCM in shared host memory, since the decoded
    block lives in the media worker and the ring has one producer.
  - Chrome gives the worklet a real-time thread only when the page is the
    outermost frame. Embedded in another site's frame it is lower priority
    [V in Chromium source, per `emscripten/` skeptic].
- The media worker is woken only by messages and `Atomics.waitAsync`, never
  by a polling timer or an animation frame. It hands the browser's decoder
  only a few chunks at a time (4 to 8 to start; gate 7 sets it) so it can
  stop at the frame budget.
- Host media objects never live in a realm that runs page script.

Three topologies are measured in gate 2: media worker to Nauta's GPU owner
(what Nauta would ship), decoders inside the GPU owner, and media worker to a
guest-owned device (what a guest on stock wasmer-webgpu gets).

**Browser gaps**, all reported through the capability answer so the guest can
fall back to its own decoder (`webcodecs §6`) [V]:

| Browser | Gap |
|---|---|
| Safari before 26 | no `AudioDecoder`; no `VideoFrame` to WebGPU |
| Firefox desktop | no `copyExternalImageToTexture` with a `VideoFrame` |
| Firefox for Android | no WebCodecs |
| Chrome on Linux | a `VideoFrame` reaches WebGPU only from Chrome 144, on recent Intel GPUs; elsewhere the answer says export is unavailable and the guest reads back |
| Safari, any | JSPI status in late 2026 not established; without it wasmer-webgpu does not run |

### 9.3 Windows

Designed from Microsoft's documentation and from Chromium's and Firefox's
source. Nothing was run. `windows.md` is the full report.

- **Which part of Media Foundation.** Windows has four decode entry points
  and two fit a WebCodecs-shaped API: decoder MFTs driven by hand (what
  Firefox does), and direct D3D11 video decoding with the host's own
  bitstream parser (what Chromium does). `IMFSourceReader` and
  `IMFMediaEngine` do not (§1).
- **Order.** First the MFT backend for H.264 and AAC: small, and the in-box
  H.264 MFT also decodes in software. It wants Annex B with in-band parameter
  sets, so the host converts. Then direct D3D11 video decoding for VP9, AV1
  and HEVC, which is what YouTube above 1080p needs. That route depends on
  the driver's profile list rather than on codec packs [I: read from
  Chromium, not tested on a clean install], and costs a parser and a
  reference-picture manager per codec, the same work §9.4 needs for Linux.
- **What Windows does not give.** N editions have no Media Foundation at all.
  HEVC and AV1 MFTs come from Store packs. The VP9 and AV1 MFTs are
  hardware-only, so software fallback is H.264 only. AC-3 left Windows 11
  24H2. An Opus MFT's presence is unconfirmed (`windows §1, §5`). All of
  these are ordinary `None` answers.
- **Frames.** Decoders write NV12 or P010 into D3D11 texture arrays, which
  cannot be shared. Reaching wgpu's D3D12 device takes one GPU copy into a
  single shareable texture, and wgpu-hal has no fence or keyed mutex to order
  the two devices (`windows §6`) [I] (gate 9). The decoder is created on the
  adapter the `target` names.
- **Lowest power** on Windows is a DirectComposition video swap chain the
  compositor can promote to an overlay. That is the tier-2 layer, and it
  conflicts with sharing the frame.
- **Audio output:** WASAPI shared mode, event-driven, `IAudioClock` for the
  position.
- **Encode:** hardware encoder MFTs are asynchronous; their `ICodecAPI`
  properties map onto the encoder config.
- **Threads:** one MTA worker thread per codec, never the window thread.
- **DRM** is `IMFMediaEngine` with PlayReady and never exposes frames.

### 9.4 Linux

- VA-API first (Intel, AMD), then Vulkan Video (the only vendor-supported
  NVIDIA route), then V4L2. Three of the four are stateless, so the host owns
  Rust bitstream parsers for H.264, HEVC, VP9 and AV1, which also validate
  input before a driver sees it (`linux-android-software §1`) [V].
- Audio output through cpal (PipeWire, PulseAudio, ALSA).
- A headless Linux server has no decoder at all. The answer is `None` and the
  guest uses its own.

### 9.5 Headless, the reference

A deterministic fake codec with stable frame hashes, a null audio sink on a
manual clock, a scriptable capability table, and injected failures (session
loss, reclaim, stall, bad chunk). It is the default cargo build, the
conformance oracle, and what CI runs natively and in Chrome with
byte-identical transcripts, as wasmer-gui does with its headless window
system.

### 9.6 Policy, limits and where the bytes go

Decoding hands attacker-controlled bytes to native code outside the Wasm
sandbox. Browsers keep decoders out of privileged processes: Firefox in
sandboxed decoder and utility processes, Chromium in the renderer's sandbox
for software and the GPU or a utility process for hardware
(`linux-android-software §6`). The ABI is handle-and-copy only, so
decoding can move to a helper process later without changing it.

**`MediaPolicy`** (embedder side) chooses, per instance, which decoder
classes may touch a guest's bytes, with a per-codec filter:

| Class | Example | Default |
|---|---|---|
| Platform hardware | VideoToolbox, DXVA, VA-API, the browser | owner decision 2 |
| Platform software | the OS's own software H.264 | owner decision 2 |
| Host-native software | dav1d, libopus compiled in | off; opt-in cargo features, royalty-free codecs only |
| Wasm codec module | reserved | not built |

Audio decoders are in the same table: AAC from a page goes to `AudioConverter`
or an MFT in the embedder's process (`panel/judge-risk`, all-designs major).
The guest is told the class (hardware, software, none, unknown). Isolation
details and OS error codes stay on the embedder's side.

**`MediaLimits`:** decoders and encoders per scope; open frames and their
bytes; decoder-internal memory, charged at `Configure` as coded area times
reference depth; decoded pixels per second; hardware sessions, arbitrated
across scopes with a record when one frees; audio outputs and ring length;
pending events.

**Kill.** Closing the scope closes every decoder and frame, wakes waiters,
and makes later imports trap, as in wasmer-gui.

**Licensing.** H.264, HEVC and AAC carry pool licences; AV1, VP9 and Opus do
not (`linux-android-software §4`) [V]. The default host compiles in none of
them. That the OS vendor carries the burden for OS decoders is an inference,
pending counsel, as is the position of the FFmpeg H.264 and AAC decoders
Nauta ships in its guest today. (Owner decision 8.)

## 10. Nauta on wasmer-media

**Deleted:** `tools/wasix/browser-page/native-media.rs`,
`src/native/media/HardwareVideoDecoder.*`, the NAPI WebCodecs provider in
`MediaSourceBindings.cpp`, and the plane pool and uploads in
`BibMediaCodec.cpp` (`nauta-consumer §5`) [V].

This applies to the WASIX build. The Emscripten build that `CLAUDE.md`
describes has the NAPI WebCodecs provider as its only codec path and cannot
import wasmer-media, so the provider stays for as long as that build does.
(Owner decision 13.)

**Stays:** `BibMediaSource.cpp` (the source buffers and the MSE player), the
MP4 parsers, pacing, and guest FFmpeg (`MediaDecoder`) as the fallback
decoder. Its frames keep today's direct plane upload;
`wmediaInstanceCreateVideoFrame` is for handing them to an encoder, and
would cost a second copy on the way to the screen.

**New guest work that wasmer-media does not do.** Nauta's demuxers handle
H.264 and AAC in MP4 only, one track per source buffer; there is no WebM
parser and `changeType` is refused (`nauta-consumer §1`) [V]. A truthful host
answer is therefore not enough: if the engine advertised everything the host
decodes, YouTube would pick VP9 in WebM or AV1 and playback would break. The
engine keeps advertising H.264 and AAC until the guest gains a WebM demuxer
(VP9, Opus), `av1C` and `hvcC` sample entries, and `changeType`. Other new
guest code: resuming at a key frame after `DecoderInterrupted`, the audio
pump thread, and a video node in the compositor's committed scenes.

**Seams** (`nauta-consumer §2-3` maps all 24):

| WebCore seam | wasmer-media |
|---|---|
| `BibMediaCodec` | video and audio decoders |
| `canPlayType`, `isTypeSupported` | `GetSupport`, `RequestSupport`, combined with what the guest's demuxers can parse |
| the player's clock (`m_time`, wall clock today) | `AudioOutputGetPosition` |
| frame to Graphite | `Export`, then planes natively or copy in the tab |
| WebCodecs web API | the same codec objects; the bindings are not built in Nauta today |
| Web Audio | not in v0: its destination pulls. A guest render-ahead thread into `AudioOutput` is possible later |
| EME, PiP | tier 2 only |

**Copies per shown frame:**

| Host | Today | With v0 |
|---|---|---|
| Tab (Chrome) | 3 CPU copies of RGBA | 0 CPU, 1 GPU blit. [V] for a copy in the decoder's own worker (Nauta's Emscripten build, untimed); [I] across a worker hop, until gate 2 |
| macOS, hardware | 2 CPU copies of NV12 | 1 CPU copy at the floor; 0 with plane import |
| Guest FFmpeg | 1 CPU copy | 1 CPU copy |

## 11. Gates before the spec

Missed refreshes and dropped frames are counted from frames that reached the
screen (a frame counter in the picture, read back), never from callbacks,
and every baseline is taken on a busy page.

Ordered so the assumption that would change the most dies first. Each is days
to a week.

| # | Experiment | Pass | If it fails |
|---|---|---|---|
| 1 | **Topology probe**, Chrome: (a) a worker that runs no guest writes a record that wakes a guest parked in `wguiInstanceWaitEvents`, without JSPI; (b) a five-minute note, not a gate: is JSPI present in Safari 26, since without it Safari can never run wasmer-webgpu; (c) on Nauta's GPU owner, a copy of a `VideoFrame` reached under a page-script frame (`drawImage(video)`, `texImage2D(video)`), with a real result code. | wake under 1 ms median; (c) works | events need JSPI and §9.2 changes; (c) failing means the owner's image path needs more than a new source type. |
| 2 | **Frame hop**: `VideoDecoder` in one worker, frame to the device's worker, copy to a texture. Three topologies (media worker to Nauta's GPU owner; decoders inside the owner; and, as a standalone probe since Nauta has no switch back to it, a guest-owned device), 1080p60 and 2160p60, under real page load such as a scroll, and a kill with frames in flight. Measure whether the frame stays GPU-backed, the cost of cloning it before the hop, and the guest's blocking wait for the copy (p50, p95, p99), against the copy as an ordered command with a result record instead of a blocking round trip, at GPU-pinned caps of 1, 2 and 3. Then repeated with a 1 s guest busy loop every 5 s, recording frozen time and pinned frames per topology (reported, not gated: a guest thread that is busy cannot present). | without the busy loop: at most 0.5% missed refreshes over 5 min; blit within 10% of same-worker; all browser processes at most 1.3x the same file in a plain `<video>` | decoders move into the device's worker |
| 3 | **Audio clock and starvation**, Chrome, under the browser's real autoplay policy (no policy flag; before and after a gesture), with the page outermost and inside a cross-origin frame, and with memory grown during playback. Also: the smallest ring and threshold with no underrun; wake latency from the worklet to the pump's write for both wake paths; what the guest's monotonic clock really is in the tab; whether decoded audio can be copied into shared memory. Then: worklet ring fed across a 1 s stall every 5 s; guest-thread pump against a host-side decoder link; flash-and-beep offset; Bluetooth switch; tab hidden 10 min. | 0 underruns; offset within 20 ms wired, 40 ms after a device switch | add the decoder-to-output link; position is flagged `Estimated` |
| 4 | **wgpu Metal chain**: IOSurface planes as wgpu textures, pixel-checked, with surface recycling watched. **Partly done** on one machine (§9.1). Left: the copy form (the host's YUV-to-RGB blit); real content with B-frames; cropped, BT.601 and full-range streams; a 10-minute run; whole-process CPU at real pacing against today's upload; an Intel Mac; the same import on Dawn. | so far: byte-identical planes; the recycling hazard reproduced and fixed with a use count | n/a |
| 5 | **Capability trace**: log every `isTypeSupported`, `canPlayType` and `decodingInfo` YouTube, Shorts and TikTok make from the in-tab guest, under three answer tables. | defines the cache key and miss rule | none; it is an input |
| 6 | **Browser codec semantics**: 100 seeks with `reset()` then `configure()`; duplicate and negative timestamps; decode-only chunks. Chrome now; Safari and Firefox before the freeze, because the answer shapes the ABI. | seek-to-frame time in line with native | `Reset` keeping the configuration becomes a feature bit |
| 7 | **Real frame budgets**: hold frames until output stops, on Chrome; later Safari, an MFT and VA-API. Count frames delivered after the last accepted chunk, and run with one frame held throughout. (VideoToolbox is answered: it never stops, §9.1.) | sets `maxOpenFrames` | the number becomes advice |
| 8 | **Reclaim and resume**: pause 30 s (a browser may reclaim an idle codec); hide the tab while playing. | no create-and-lose loop; first new frame within 250 ms of `play()` | lazy re-creation rule changes |
| 9 | **Windows hand-off**, before its milestone: D3D11-written NV12 read on wgpu's D3D12 queue without fences. | correct frames at 60 and 120 fps on three vendors | CPU planes stay the Windows path |
| 10 | **Feeds**: a page with ten short progressive H.264 + AAC clips, three alive at once, swapped every 2 s, muted autoplay. This is the TikTok and Shorts shape. | no decoder or frame leak; no unrecoverable failure; time from `play()` to first frame recorded | add a call that releases a decoder's platform session and keeps the decoder, with a record when a session frees |

## 12. Milestones

**Two things about measuring against YouTube.** YouTube stops serving media
to Nauta after about 55 to 60 s on both hosts, because its attestation
rejects the client (`docs/plans/youtube-playback.md`). wasmer-media does not
change that. So every watch-page criterion below is measured over seconds 10
to 55, and anything longer runs on a local MSE page serving the same streams.
That page, a flash-and-beep clip for A/V offset, and the offset measurement
itself do not exist today (the only local MSE fixture is two seconds long)
and are M0 deliverables. Second, today's 21-22% CPU figure is for the browser
process alone on a silent local 1080p60 clip, not for the watch page.

| | Deliverable | Exit |
|---|---|---|
| **M0** | Gates 1 to 8 and 10; the local fixtures; an in-tab baseline on today's build; a re-run of the independent compositor's latency and stall rate. All browser gates run on Chrome only (decision 5). | The browser topology and the audio structs are decided by measurement. |
| **M1** | `spec/media.json`, codegen, header, the headless host natively and in Chrome, the wasmer-webgpu seam with CPU planes. Encoders and frame constructors included. | Identical transcripts on both hosts. A property test where the guest never polls and every producer runs at its limit. Open frames, audio data and external images are zero at instance destruction in every test. Three small ports run: an SDL3 audio driver (run with an app that pushes unconditionally, one using SDL's get-callback, a start while blocked, a pause, and a 1 s main-thread stall), an FFmpeg-style send/receive wrapper, and a decode-to-encode loop by handle. |
| **M2** | macOS: VideoToolbox, AudioToolbox, the output unit. Nauta native on it. | Watch page, 1080p60 H.264 + AAC, with sound, and the local page for 5 min: 0 dropped frames in steady state (already true today without sound), A/V offset within 40 ms on the local clip. On the silent local clip, browser-process CPU no worse than today's 21-22%; the decoder helper's CPU reported beside it. |
| **M3** | Browser host on Chrome: the media worker, the page half for audio (shipped by wasmer-media, loaded by the embedder next to wasmer-gui's page script), JS SDK wiring. In Nauta: the shell loads the page half and the GPU owner accepts a frame by its id. | Same pages: at most 0.5% dropped frames in steady state (the only in-tab figure, about 10% at 480p60, predates the GPU owner being the default and is for the CPU-copy path; take a baseline on today's build first, at 480p60 and 1080p60, with the worst main-thread stall), A/V offset within 40 ms. Frames dropped during YouTube's boot are reported, not gated. CPU of all browser processes against the same file in a plain `<video>`, reported against the target of decision 12. The feed page of gate 10 passes. |
| **M4** | Plane import on macOS; a video node in Nauta's committed scenes; the audio pump and frame choice on guest threads other than the main one (in the tab this needs the independent compositor, decision 10). | Native: CPU below today's, by the few points §9.1 predicts and no more; at most 2 frames dropped per 1 s main-thread stall; frames dropped in YouTube's first 12 s (today 197-248) measured and reported. |
| **M5** | Hosts: VP9 and AV1 decode; Windows (MFT, then D3D11 video); Linux (VA-API); real encoder backends. Guest: the WebM demuxer, AV1 sample entries and `changeType` of §10. | The H.264 page on each new host. YouTube at 1440p or above through VP9 and through AV1 on each host that reports them. A decode-to-encode test through the C API. |
| **Freeze** | `wasmer_media_v0` becomes grow-only. | Nauta and the three ports run unchanged on native, tab and headless hosts. |
| **Later** | The renderer module, after a layer spike (`panel/judge-perf` gate 5); Safari; a helper process for decoding. | |

Until the freeze the host checks the exact minor version, as wasmer-gui does
while its major is 0.

## 13. Decisions for the owner

Each has a recommendation except 8, which is an action. Decision 5 is made.
Decisions 10b and 10c are made by M0's measurements. The rest can wait for
M1.

1. **Does the renderer and layer tier wait?** Three options. (a) All of it
   waits, as a separate module after v0: recommended. (b) A minimal
   host-presented layer, with one generic presenter per host, is built right
   after M3 behind a spike; it is the only way to smooth in-tab video under a
   busy guest that does not depend on the independent compositor (10b). (c)
   Both tiers at once, which
   puts 92 functions and layer work in two siblings ahead of the first real
   frame.
2. **Default policy on Windows and Linux.** Recommended: the cargo default is
   headless only, and the CLI's `--experimental-media` allows OS decoders in
   the embedder's process. The strict alternative leaves both without hardware
   decode until a helper process exists.
3. **Encoders in the v0 header?** Recommended: yes, with the headless host,
   real backends at M5. Otherwise frame and chunk types freeze with one kind
   of user.
4. **The wasmer-webgpu seam under its strict-import rule.** Recommended: a
   separate leniently stubbed module for the three media imports (a name that
   does not begin `wasmer_webgpu_v`, and results that use 0 for
   "unimplemented", which `WGPUStatus` does not have). Its first release is
   still a coupled one: a wasmer-webgpu that predates the module cannot start
   the guest. After that, later seam functions degrade to stubs. The
   alternative is to put them in `wasmer_webgpu_v0` and always release the
   two together.
5. **Is in-tab Safari part of the bar?** **Decided 2026-11-11: Chrome
   first.** Every browser gate and the M3 exit run on Chrome only. Safari
   moves to "Later". Two things still touch other browsers before the
   freeze, because they shape the ABI rather than the bar: the codec
   semantics of gate 6, and the capability answers that report each
   browser's gaps (§9.2). A guest on Safari or Firefox gets truthful `None`
   answers and falls back to its own decoder; nothing is tuned for them.
6. **Is DRM ever a goal, and on which host?** Recommended: not for v0;
   reserved as in §8. If the answer is never, tier 2 must be justified by
   power and smoothness alone.
7. **Should a host with media disabled serve the module as stubs?**
   Recommended: yes. It differs from wasmer-gui and wasmer-webgpu today.
8. **Legal review** of calling OS decoders, and of the FFmpeg H.264 and AAC
   decoders in Nauta's guest, before anything is published.
9. **Playback speed with pitch preserved:** a host feature, or a guest
   library? Recommended: guest library first; it is portable code.
10. **The GPU owner and the compositor thread in the tab.** An earlier
    draft asked whether Nauta's shared GPU-owner worker should become the
    in-tab default. Reading the code answered that: it already is, for every
    in-tab launch since 2026-11-04, with no switch back, because WebGL needs
    synchronous GPU calls under page script. What remains is three separate
    questions.
    - **10a. Media builds on the GPU owner.** Not a choice. It gives two
      things: the per-frame copy needs no JSPI, and page script can draw
      video to a canvas. Both need the owner to accept a frame by id, which
      is new work in a Nauta-only patch (§6.2).
    - **10b. Does the independent compositor thread become the in-tab
      default?** This, not the owner, is what lets video present while the
      main thread is busy. It is opt-in (`compositor=1`). When last measured,
      on 2026-10-19, it was slower: hover 68 ms against 18, click 80 against
      31, with a permanent present stall about once in 300 to 900 clicks that
      was never explained
      (`docs/research/browser-scheduling-and-threads-2026-10-19.md`) [V]. With
      it on, video is painted into tiles by the main thread, so today it
      makes video worse; a video node in its scenes does not exist.
      Recommended: decide after re-measuring it on the current build and
      after gate 2's busy-loop run, not now. Until then, in-tab stall
      survival is not promised.
    - **10c. Where decoders live in the tab:** in their own media worker,
      or inside the GPU owner. Neither is favoured; decided by gate 2.

    Two costs of the GPU owner itself that were never measured, because the
    default was flipped for WebGL without a matched run: the extra hop for
    ordinary rendering, and one more blocking round trip per shown video
    frame. And no test covers the owner crashing or hanging: a guest then
    sleeps up to 30 s and retires its client, with no reconnect.
11. **Does the default host ship any software codec?** Recommended: no;
    royalty-free ones (dav1d, libvpx, libopus) as opt-in cargo features. The
    cost: outside H.264 and AAC there is then no fallback, because the
    guest's FFmpeg has only those two. AV1 is absent on Macs before M3; VP9
    and AV1 on Windows exist only with hardware; a Linux server has nothing;
    NVIDIA on Linux has no path until Vulkan Video. Sites then choose H.264
    at 1080p or below there. Two research reports recommend the opposite for
    VP9 and AV1 (`apple`, `videotoolbox/decode`): bundling dav1d and libvpx
    by default, which costs binary size and puts native parsers of untrusted
    bytes in the host. Whether those decoders are fast enough as Wasm in the
    guest instead is unmeasured.
12. **The power target for v0.** Recommended: in the tab, all browser
    processes within 1.3x of the same file in a plain `<video>`, set for good
    after gate 2; natively, today's figure minus the plane copy. Parity with
    the hosting browser needs the tier-2 layer, so choosing parity means
    decision 1 is (b) or (c).
13. **The Emscripten build.** wasmer-media is a WASIX import module. The
    Emscripten build has two media paths, the NAPI WebCodecs provider and a
    host-page `Audio()` mirror for `<audio src>`, and neither can import
    wasmer-media. Recommended: keep both until that build goes.
14. **Names.** `wasmer-media`, module `wasmer_media_v0`, header
    `<wasmer/media.h>`, prefix `wmedia`; the cross-project imports owned by
    wasmer-webgpu. And retiring the `/bib-media/h264` file device once Nauta
    runs on the module. Recommended: as written.

## 14. Risks

- **The browser frame path is inference.** "No CPU copy, one GPU blit" in the
  tab rests on a `VideoFrame` staying GPU-backed across a worker hop. Gate 2.
- **Browser audio position may be too coarse** to be the master clock,
  Bluetooth worst. Gate 3.
- **YouTube stops serving Nauta after about a minute** (§12). Until the
  engine-fidelity work in `docs/plans/youtube-playback.md` fixes that, "plays
  YouTube" means the first minute, whatever wasmer-media does.
- **In the tab, v0 alone does not survive a busy main thread.** Presenting
  from a second guest thread needs Nauta's independent compositor, which is
  opt-in, last measured slower, has an unexplained stall, and has no video
  node (decision 10b); or the tier-2 layer. How bad the problem is in the tab
  is itself unknown: the stall and dropped-frame figures this document quotes
  (0.44 to 0.99 s; 197-248 frames in YouTube's first 12 s) were measured on
  the native browser.
- **The in-tab frame path goes through a Nauta-only patch.** The GPU owner is
  not part of upstream wasmer-webgpu, whose contract is the opposite (GPU
  objects belong to the worker that made them). The media seam of §6.2 has
  to be built twice in the browser: in wasmer-webgpu's JS host, and in
  Nauta's owner.
- **VP9, AV1 and HEVC from real sites need guest work** that is not part of
  this project (§10).
- **Power parity is not claimed.** A guest-driven pipeline cannot use overlay
  planes. Native today is 21-22% of a core for the browser process alone on
  a silent local clip, against 14.6% for all of Chrome's processes. The
  decoder helper and kernel decode work are not in the native figure, so the
  real gap is wider. The probes put user-space hardware decode at 4 to 7% (1
  to 2 points in the caller, the rest in the helper) and the plane copy at
  one to three points. So zero-copy alone does not close the gap: most of the
  rest is compositing and presentation in the guest. Closing it fully needs
  the layer.
- **The clock in the tab.** The design syncs video to an audio position on
  the guest's monotonic clock, and in the tab that clock is wall time with a
  coarse stated resolution at the pinned SDK (§7). Gate 3 measures what it
  really is; fixing it belongs to the SDK.
- **A feed of many players** may exhaust hardware decoder sessions, and v0
  has no call that releases a session while keeping its decoder. Gate 10
  decides whether one is added.
- **The encoder half is specified less deeply than decode.** It has no
  consumer in Nauta yet; the decode-to-encode port in M1 is what will test
  it.
- **The macOS results are from one machine.** Nothing was run on an Intel Mac, 
