# wasmer-media, design B: two tiers from day one

Date: 2026-11-11. Panel stance B. Design only: nothing was built or run for this file.

**Citations.** Research reports in `docs/research/wasmer-media-2026-11-11/` are cited as
`SIB` (siblings.md), `NAU` (nauta-consumer.md), `WC` (webcodecs.md), `MSE`
(mse-eme-sites.md), `APL` (apple.md), `WIN` (windows.md), `LNX`
(linux-android-software.md), `PRI` (prior-art-apis.md), `OUT` (output-sync.md), followed by
the section. Code is cited as `path:line`. Prefixes: `GUI/` and `WGPU/` are the sibling
checkouts under the scratchpad `refs/` directory; `WK/` is
`third_party/WebKit/Source/WebCore/`; `HAL/` is
`~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/wgpu-hal-29.0.4/src/`; other paths
are relative to this repository. **[I]** marks my own inference or proposal. Everything
without a citation in sections 3 and 4 is the proposal itself.

---

## 1. Thesis

The stance, in five lines:

1. v0 ships two tiers over one set of types. Tier 1 is WebCodecs-shaped: decoders, encoders,
   frame and audio-data handles, an audio ring with a position clock. Tier 2 is one object
   family, `Renderer` / `Track` / `VideoLayer`: the host takes the same demuxed chunks and
   owns decode, the timeline and presentation.
2. Tier 2 is in v0 because five things cannot be built from tier 1 by any guest:
   presentation that survives a busy or blocked guest thread, a timeline driven by the audio
   device, system-composited video (power, HDR), surface-bound and protected pipelines, and a
   browser path that needs neither WebCodecs nor WebGPU nor JSPI.
3. A renderer has two video targets. **Frames**: the guest composites and pulls the
   host-chosen current frame at its own redraw. **Layer**: the host composites the video
   under the guest's surface, in a rectangle of a wasmer-gui window.
4. Tier 2 is not a second API. It reuses the chunk struct, the decoder configs, the support
   query, the frame handle, the event queue and the error classes of tier 1. Its generic
   implementation is tier-1 backends plus one synchronizer, so every host with tier 1 has
   tier-2 Frames.
5. Tier 1 is never optional and tier 2 is never the only way to pixels. The two shipped
   host-owned players that had no way out for frames both grew escape hatches (PRI §14,
   mistake 20).

**Is WebCodecs strong enough as the model?** For the codec half, yes, almost unchanged: four
codecs, configure / decode one access unit / drain / reset / close, codec strings and
description bytes from the registry, presentation-order output (WC §8.1, Implications 1, 8,
9). It maps one-to-one onto VideoToolbox (APL Implications 1), onto both viable Windows
backends (WIN Implications 1) and onto what Linux backends need after host-side parsing (LNX
§8 items 1-3). It is not strong enough in four places, and each is a decision in this file:

| Gap in WebCodecs | Evidence | What this design does |
|---|---|---|
| Callbacks and promises on the owning thread's event loop | WC §1.3, §8.2 | Event records, tagged requests, one wait (section 4) |
| Unbounded input, silent stall on held frames, no reorder or pending signal, no decode-only flag, destructive drain only, every error fatal | WC §1.4, §3.4, §7.3, §8.3; NAU §5.7 | `WouldBlock`, a stated frame budget and a stall record, `reorderFrames`, `DecodeOnly`, a drain feature bit, non-fatal error actions (sections 3, 5) |
| No output: no audio sink, no clock, no sync, no GPU contract | WC §7.1 | `AudioOutput` with a position snapshot; the frame contract lives in wasmer-webgpu (sections 6, 7) |
| No protected content, and none coming: "EME with WebCodecs still needs MSE" | WC §7.2 | Tier 2, whose sink is not a decoder (section 11) |

So WebCodecs is the model for *codecs* and has nothing to say about *playback*. Stance B
fills the playback half with a second model instead of leaving it to every guest.

**What role does MSE play?** MSE is two things (MSE §0): a bookkeeping algorithm (segment
parsing, track buffers, `buffered`, eviction) and a platform pipeline (decode, render, audio
clock). All three engines keep the bookkeeping in portable engine code (MSE §2.6), Nauta
already runs WebCore's in Wasm (NAU §1.1), so the bookkeeping stays in the guest. The
*pipeline* half of MSE is exactly tier 2: its boundary is "enqueue a demuxed coded frame",
which is where WebKit (`AudioVideoRenderer`), Chromium (`DemuxerStream`) and Gecko cut
(MSE §2.6). MSE's realities also shape tier 1: decode-only pre-roll, in-order reconfigure at
a key frame, cheap reset (NAU Implications 15). MSE byte-stream ingestion is reserved, not
built, for one case: EME when the host is a browser (MSE §6.2 step 3).

---

## 2. Layering and scope

```
 guest          demux, MSE bookkeeping, page semantics, compositor
                     │  WMEDIAEncodedChunk (one access unit, WebCodecs framing)
        ┌────────────┴───────────────┐
        ▼ tier 1                     ▼ tier 2
  VideoDecoder  AudioDecoder     Renderer ─── Track (video) , Track (audio)
  VideoEncoder  AudioEncoder        │   host: decode, reorder, timeline, cadence, audio device
        │            │              ├── target Frames ── AcquireFrame ──► VideoFrame
        ▼            ▼              └── target Layer ──► VideoLayer (rect of a wasmer-gui window)
   VideoFrame    AudioData                                   ▲
        │            │                                       │ VideoLayerPresentFrame
        │            └─► AudioOutput (ring + position clock) │ (tier-1 frames on a layer)
        ├────────────────────────────────────────────────────┘
        ├─► CopyTo (guest memory)
        └─► GetExternalImage ─ token ─► wasmer-webgpu: copy to texture / import planes
```

### 2.1 In v0 (92 functions in `wasmer_media_v0`, 2 in `webgpu_wasix.h`)

- Instance, features, a batch support query and a synchronous cached answer.
- Video and audio decoders. Video and audio encoders.
- `VideoFrame` and `AudioData` handles: info, copy to guest memory, clone, close; frames can
  be made from guest pixels (encoder input, guest-decoded frames).
- `AudioOutput`: push ring, position snapshot, start/pause/flush, volume.
- Tier 2: `Renderer` (tracks, rate/time control, seek, time actions, clock snapshot, stats),
  video targets Frames and Layer, `VideoLayer` bound to a wasmer-gui window by its surface
  selector, also usable by tier-1 frames.
- One event queue per instance, poll / wait / wake, tagged requests.
- In wasmer-webgpu: copy an external image into a guest texture (both hosts), import an
  external image as plane textures (native, feature-gated).

"In v0" means in the header, the spec, the headless host and the conformance programs from
the first milestone. Real backends arrive per milestone (section 13); a host without one
answers through features and the support query, never by failing to instantiate
(NAU §5.1).

### 2.2 Reserved (names fixed now, nothing implemented)

| Slot | Kind | For |
|---|---|---|
| `WMEDIAFeatureName_KeySystems = 0x40`, `_ProtectedLayers = 0x41` | features | EME (section 11) |
| `WMEDIAFeatureName_ByteStreamAppend = 0x42` | feature | MSE bytes into a renderer, browser-host EME only |
| `WMEDIAFeatureName_PictureInPicture = 0x43`, `_RemotePlayback = 0x44` | features | PiP and AirPlay/Cast on a layer |
| `WMEDIAFeatureName_AudioDevices = 0x45` | feature | output device list and selection (`setSinkId`) |
| `WMEDIAFeatureName_AudioCapture = 0x46`, `_VideoCapture = 0x47`, `_DisplayCapture = 0x48` | features | capture; produces the same `VideoFrame` / `AudioData` (APL §8, WIN §10) |
| `WMEDIAFeatureName_EventFd = 0x49` | feature | one `poll()` over sockets, gui and media (SIB §8.3) |
| `WMEDIAFeatureName_FrameFromTexture = 0x4B` | feature | WebGPU texture into an encoder (OUT §7) |
| `WMEDIAFeatureName_MemoryPressure = 0x4E`, `_Lifecycle = 0x4F` | features | eviction trigger (MSE Implications 11); iOS background (APL Implications 20) |
| `WMEDIASType_ChunkEncryption = 0x0001` | chained on `WMEDIAEncodedChunk` | scheme, key id, IV, subsample map, crypt/skip pattern |
| `WMEDIASType_RendererKeySystem = 0x0002` | chained on `WMEDIARendererDescriptor` | key system binding |
| `WMEDIASType_TrackByteStream = 0x0003` | chained on `WMEDIATrackDescriptor` | MIME type of a byte-stream track |
| `WMEDIASType_AudioOutputDevice = 0x0004` | chained on `WMEDIAAudioOutputDescriptor` | device id |
| `WMEDIASType_GpuAffinity = 0x0005` | chained on decoder configs and layer descriptors | pair a decoder with one WebGPU device (WIN Implications 11, LNX §8 item 8); in v0 the embedder wires the adapter [I] |
| `WMEDIAChunkFlags_Protected = 0x08` | flag | sample is encrypted |
| `WMEDIAStatus_Opaque = 0x11` | status (live in v0) | pixels of this frame cannot be read or imported |
| `WMEDIAPixelFormat_Opaque = 1` | enum (live in v0) | frame whose format the host does not reveal (WC §3.1 `format == null`) |
| Event types `0x40`-`0x42`, `0x50`, `0x51`, `0x60`-`0x63` | records | section 4.3 |
| Functions `wmediaInstanceRequestKeySystemAccess`, `wmediaKeysCreateSession`, `wmediaKeySession{GenerateRequest,Update,Load,Close,Remove}`, `wmediaKeysSetServerCertificate`, `wmediaKeysGetStatusForPolicy`, `wmediaRendererSetKeys`, `wmediaTrackAppendBytes`, `wmediaTrackRemoveRange`, `wmediaVideoLayerSetPictureInPicture`, `wmediaInstanceGetAudioDevices` | imports | stubbed to `Unimplemented` on a v0 host by the import rule (SIB §1) |
| `wgpuWasixDeviceImportExternalTexture`, `wgpuWasixTextureExportExternalImage`, `WGPUFeatureName_WasixExternalTexture = 0x00070002` | wasmer-webgpu | zero-copy `texture_external`; texture to frame |

### 2.3 Rejected

| Rejected | Why |
|---|---|
| Host-to-guest callbacks, pull audio | House rule (SIB §3a, §3d); a blocked worker cannot be called (PRI §15b) |
| Host MSE (byte-stream append) as the base | Duplicates the guest's bookkeeping with host-specific eviction and `buffered`; widens what the host parses from the page (MSE §2.6, §6.1). Reserved for browser EME only |
| Demuxers, muxers, `ImageDecoder`, text tracks in the ABI | Every consumer brings its own (NAU §4); WebCodecs excludes them by design (WC §7.1) |
| URL or file playback in the host (`AVPlayer`, `<video src>`, `IMFSourceReader`) | The host would fetch media, which breaks the Wisp invariant (`docs/summaries/analysis-media-playback.md:44-49`, `CLAUDE.md`); also no samples, no MSE (APL §5.1, WIN §3.4) |
| Stateless decode (guest parses, host takes picture parameters) | PRI §14 mistake 1. WIN Implications 13 raises it for sandboxing; it would be a different import set and is not v0 |
| Native handles to the guest (IOSurface id, `HANDLE`, fd) | OUT §3.2 C; the Dawn host already refuses them (`WGPU/docs/dawn.md:71-74`) |
| GPU functions in the media header | They are methods of device and queue on the web and the surface precedent puts the consuming struct in the WebGPU header (OUT §3.3) |
| Audio ring in guest memory | The host would keep a guest pointer (SIB §2 "Who allocates"; PRI Open question 4) |
| The host writing guest memory after a call returned (promise-style `copyTo`) | Same rule. `VideoFrameCopyTo` blocks instead (section 3.8) |
| Tier 2 writing into a guest `WGPUTexture` on its own schedule | The guest's device is used on the guest's thread; in a browser it lives in a worker that may be blocked (SIB §7) [I] |
| Reference counts on anything but frames and audio data | gui has none (SIB §2); frames need `clone` because a compositor holds the shown frame while the player moves on (PRI §15c) |
| Tier 2 as the only tier | PRI §14 mistake 20; CSS effects, canvas and WebGPU need frames (MSE §3.2) |

### 2.4 Why tier 2 is worth its cost now

Each row: what tier 1 alone leaves the guest to do, and the evidence that it matters.

| Claim | Evidence | Why tier 1 cannot give it |
|---|---|---|
| **Smooth video while the guest main thread is busy** | Nauta drops 197-248 frames in YouTube's first 12 s, Chrome 8; cause: "Frames are presented by the main thread, so a long task drops them" (`docs/plans/youtube-playback.md:267-283`) | A tier-1 pipeline needs a guest thread that is never busy to pump chunks, pick frames and feed audio. WebCore's port here runs "Main thread only" (`src/embedder/BibMediaCodec.h:10`). In a browser a second guest thread is another Worker whose GPU objects cannot be shared (SIB §7). In tier 2 the host *is* that thread: it holds seconds of compressed samples, so a 1 s guest stall starves nothing |
| **A/V sync quality** | The best clock is the audio renderer's own; WebKit hangs video on `AVSampleBufferRenderSynchronizer`'s timebase and can pin a start to a host time (APL §5.1, §5.2 item 11) | Tier 1 gives the guest a sampled `(framesPlayed, hostTime)` pair to extrapolate (section 7). Good, but rate changes with pitch correction, exact scheduled starts and stall-at-time are host-side jobs (OUT §6.4; MSE §5.3 item 6) |
| **Power** | Native 1080p60: 21-22% of a core against Chrome's 14.6%; VideoToolbox is about 6%, plane upload about 3%, the rest compositing, presentation, clock, wgpu and Metal threads (`docs/plans/youtube-playback.md:171-215`). The lowest-power path "is not WebGPU at all" (WIN §1 item 6, §6.4) | Tier 1 always draws the frame with the guest's GPU pass. A layer lets the system scan the decoder surface out and lets the guest stop redrawing at 60 Hz. The saving is measured nowhere in this repository: gate S2 in section 13 [I] |
| **DRM** | Hardware-secure paths never give frames to the application (MSE §4.3); in a browser EME exists only on `HTMLMediaElement` (MSE §3.1; WC §7.2) | The sink must take encoded samples and present them itself (OUT §4). That is the tier-2 object, not a decoder variant |
| **PiP, AirPlay** | Need `AVSampleBufferDisplayLayer` or an element (APL §5.1 table; MSE §3.2 last row) | No system player object exists in tier 1 |
| **HDR** | wasmer-webgpu windows present "in sRGB with standard tone mapping only" (`WGPU/src/host/surface.rs:423-430`, cited in OUT §1.2); browsers' WebGPU targets are `srgb`/`display-p3` (WC §7.3) | HDR through tier 1 is blocked on the WebGPU hosts. A system layer tone-maps today (APL §5.1 table) |
| **Android** | Adaptive playback only on a Surface; secure decoders output only to a Surface; "present at time T" is the efficient call (LNX §3.1, §3.3) | "A frame the guest later uploads" forces the slow path |
| **Browser reach** | Safari 16.4-18.x has no `AudioDecoder`; Firefox for Android has no WebCodecs; Firefox has no `copyExternalImageToTexture` for a `VideoFrame` (WC §5.4, §6.1) | A real `<video>` + `MediaSource` needs none of these, and no JSPI (section 8.5) |

What it costs, stated plainly:

| Cost | Size |
|---|---|
| A generic synchronizer and cadence picker in the host (Rust, shared by every native backend, the headless host and the browser media worker) | One component; the logic every guest would otherwise write (Chromium's `VideoRendererAlgorithm`, OUT §6.2) |
| Apple backend over `AVSampleBufferRenderSynchronizer` + audio renderer + display layer | Needed for layer, PiP, FairPlay; WebKit's `AudioVideoRendererAVFObjC` is the template (APL §5.2) |
| Browser element backend: an fMP4 muxer in the JS host, a `<video>` and `MediaSource` driven as a sample pipeline | New and unproven here: gate S1 |
| Layer compositing in wasmer-gui (host and page halves) and transparent surfaces in wasmer-webgpu | Section 11.3 |
| A second playback path in the first consumer | Removes more guest code than it adds (section 12); OUT §6.4 names this cost |
| What the guest loses in layer mode | Section 11.2, exact list |

A design that reserves tier 2 and builds it later pays the same costs later and one more:
the frame, chunk and event types would have frozen without their second user. gui was held
open until its real consumers ran for the same reason (SIB §8.2).

---

## 3. Object model and the v0 function list

### 3.1 Conventions (wasmer-gui's, verbatim unless noted)

- Import module `wasmer_media_v0`; header `<wasmer/media.h>`; every function is declared
  with `WMEDIA_IMPORT(name)`; there is no guest library (`GUI/include/wasmer/gui.h:28-34`).
- `WMEDIA_ABI_VERSION = major << 16 | minor = 0x00000001`. The instance descriptor's INIT
  macro carries it. While major is 0 a host refuses another minor, because a minor may lay
  structs out anew (`GUI/include/wasmer/gui.h:13-16`). The module is declared grow-only when
  Nauta and one non-browser consumer run unchanged (section 13, M7).
- Every function returns `WMEDIAStatus` or `void`. Exceptions marked `stub_result:
  exception` in the spec: `wmediaGetVersion`, `wmediaHasFeature` (SIB §1).
- An import name this host does not know is stubbed to return 0 = `Unimplemented`
  (SIB §1). A known import with another signature does not link.
- Handles are `uint32_t`, typed, `(generation << 20) | (index + 1)`, 0 is never a handle,
  valid on every guest thread, checked on every use (`GUI/src/host/table.rs:55-68`). One
  table per `MediaScope` (a command and what it spawns), as gui (SIB §2).
- The guest allocates. The host copies in and out during the call and keeps no pointer. A
  pointer outside linear memory traps; any other decoding error is a status (SIB §2).
- Structs are passed by pointer, never by value (`GUI/codegen/spec.py:458`). Extensible
  descriptors start with `const WMEDIAChainedStruct* nextInChain`. A `NULL` descriptor means
  its INIT values. Unknown `sType`s are skipped unless `WMEDIA_STYPE_MUST_UNDERSTAND` is set.
- C structs below are in logical field order with ordinary wasm32 layout (pointers and
  `size_t` 4 bytes, `uint64_t` and `double` 8-aligned); `abi_check.gen.c` pins every size
  and offset (SIB §4). Event records are a wire format with stricter rules (section 4.1).
- Strings are UTF-8 `WMEDIAStringView { const char* data; size_t length; }`,
  `length == WMEDIA_STRLEN` meaning NUL-terminated.
- Units: media times `int64_t` microseconds, durations `uint64_t` microseconds (WebCodecs,
  WC §8.1); host times `uint64_t` nanoseconds on the clock of `wmediaInstanceGetTime`;
  frame rates in thousandths of a hertz (`GUI/include/wasmer/gui.h:1646-1647`); sizes in
  physical pixels.
- Functions never block unless the table says "blocks". The spec flags those `blocking`.
  `wmediaInstancePollEvents` and `wmediaInstanceWaitEvents` are flagged `signals`
  (SIB §3a).
- Statuses every function can return and that the tables below do not repeat:
  `InvalidHandle` (null, stale or wrong type), `InvalidArgument` (enum value, chain,
  non-UTF-8 string, missing pointer, non-zero reserved field), `Unimplemented`. Every
  import of a closed scope traps with "the program was stopped" (SIB §5).

```c
#define WMEDIA_IMPORT_MODULE        "wasmer_media_v0"
#define WMEDIA_ABI_VERSION          (0x00000001U)
#define WMEDIA_MAX_EVENT_SIZE       (8192)
#define WMEDIA_STRLEN               (SIZE_MAX)
#define WMEDIA_WAIT_FOREVER         (UINT64_MAX)
#define WMEDIA_TIME_NONE            (INT64_MIN)     /* a media time that is not given */
#define WMEDIA_HOST_TIME_NOW        (0)             /* as a host time: as soon as possible */
#define WMEDIA_REORDER_UNKNOWN      (0xFFFFFFFFU)
#define WMEDIA_QUANTIZER_NONE       (0xFFFFFFFFU)
#define WMEDIA_STYPE_MUST_UNDERSTAND (0x80000000U)

typedef uint32_t WMEDIABool;
typedef uint64_t WMEDIAFlags;

typedef uint32_t WMEDIAInstance;
typedef uint32_t WMEDIAVideoDecoder;
typedef uint32_t WMEDIAAudioDecoder;
typedef uint32_t WMEDIAVideoEncoder;
typedef uint32_t WMEDIAAudioEncoder;
typedef uint32_t WMEDIAVideoFrame;     /* reference to a decoded picture; explicit close */
typedef uint32_t WMEDIAAudioData;      /* reference to a PCM block; explicit close */
typedef uint32_t WMEDIAAudioOutput;
typedef uint32_t WMEDIARenderer;       /* tier 2 */
typedef uint32_t WMEDIATrack;          /* tier 2: one elementary stream of a renderer */
typedef uint32_t WMEDIAVideoLayer;     /* a host-composited rectangle of a wasmer-gui window */

typedef struct WMEDIAStringView { const char* data; size_t length; } WMEDIAStringView;
typedef struct WMEDIAChainedStruct {
    const struct WMEDIAChainedStruct* next;
    uint32_t sType;
} WMEDIAChainedStruct;

typedef enum WMEDIAStatus {
    WMEDIAStatus_Unimplemented   = 0x00,  /* the host has no such function; nothing written */
    WMEDIAStatus_Success         = 0x01,
    WMEDIAStatus_Error           = 0x02,
    WMEDIAStatus_Unsupported     = 0x03,  /* known, but not here or not enabled */
    WMEDIAStatus_InvalidArgument = 0x04,
    WMEDIAStatus_InvalidHandle   = 0x05,
    WMEDIAStatus_BufferTooSmall  = 0x06,  /* the size needed was written; nothing else was */
    WMEDIAStatus_Pending         = 0x07,  /* the answer needs a request first */
    WMEDIAStatus_Denied          = 0x08,  /* user, permission or embedder policy */
    WMEDIAStatus_LimitExceeded   = 0x09,  /* an embedder limit */
    WMEDIAStatus_NotFound        = 0x0A,
    WMEDIAStatus_Busy            = 0x0B,
    WMEDIAStatus_Lost            = 0x0C,  /* the host side of the object is gone */
    WMEDIAStatus_Cancelled       = 0x0D,
    /* 0x00-0x0D are wasmer-gui's values (GUI/include/wasmer/gui.h:155-191). Media adds: */
    WMEDIAStatus_WouldBlock      = 0x0E,  /* bounded input is full; a record will say when */
    WMEDIAStatus_InvalidState    = 0x0F,  /* not configured, closed, or wrong target mode */
    WMEDIAStatus_KeyRequired     = 0x10,  /* the next chunk must be a key chunk */
    WMEDIAStatus_Opaque          = 0x11,  /* these pixels cannot be read or imported */
    WMEDIAStatus_Force32         = 0x7FFFFFFF
} WMEDIAStatus;
```

### 3.2 Shared value types

```c
typedef enum WMEDIAMediaKind { WMEDIAMediaKind_Video = 1, WMEDIAMediaKind_Audio = 2 } WMEDIAMediaKind;

/* ITU-T H.273 code points, as WebCodecs VideoColorSpace (WC §8.1) and CoreVideo's integer
   converters (APL §2.5). 2 = unspecified for the first three. */
typedef struct WMEDIAColorSpace {
    uint8_t primaries;   /* 1 bt709, 5 bt470bg, 6 smpte170m, 9 bt2020, 12 p3-d65 */
    uint8_t transfer;    /* 1 bt709, 13 srgb, 16 pq, 18 hlg */
    uint8_t matrix;      /* 0 rgb, 1 bt709, 5 bt470bg, 6 smpte170m, 9 bt2020-ncl */
    uint8_t range;       /* 0 unspecified, 1 limited, 2 full */
} WMEDIAColorSpace;

typedef enum WMEDIAHardwarePreference {
    WMEDIAHardwarePreference_NoPreference    = 1,
    WMEDIAHardwarePreference_PreferHardware  = 2,
    WMEDIAHardwarePreference_PreferSoftware  = 3,
    WMEDIAHardwarePreference_RequireHardware = 4   /* not in WebCodecs; LNX §8 item 9 */
} WMEDIAHardwarePreference;

typedef enum WMEDIAPixelFormat {
    WMEDIAPixelFormat_Opaque   = 1,   /* host does not reveal it; CopyTo may still work in RGBA */
    WMEDIAPixelFormat_I420     = 2,  WMEDIAPixelFormat_I420A    = 3,
    WMEDIAPixelFormat_I422     = 4,  WMEDIAPixelFormat_I444     = 5,
    WMEDIAPixelFormat_NV12     = 6,
    WMEDIAPixelFormat_NV12A    = 7,   /* Apple 'v0a8' (APL §2.5); not in WebCodecs */
    WMEDIAPixelFormat_P010     = 8,   /* 10 bits in the high bits of 16; not in WebCodecs (WC §3.2) */
    WMEDIAPixelFormat_I420P10  = 9,  WMEDIAPixelFormat_I422P10  = 10,
    WMEDIAPixelFormat_I444P10  = 11, WMEDIAPixelFormat_I420P12  = 12,
    WMEDIAPixelFormat_RGBA     = 13, WMEDIAPixelFormat_RGBX     = 14,
    WMEDIAPixelFormat_BGRA     = 15, WMEDIAPixelFormat_BGRX     = 16
} WMEDIAPixelFormat;

typedef enum WMEDIASampleFormat {      /* WebCodecs AudioSampleFormat (WC §4) */
    WMEDIASampleFormat_U8  = 1, WMEDIASampleFormat_S16 = 2,
    WMEDIASampleFormat_S32 = 3, WMEDIASampleFormat_F32 = 4,
    WMEDIASampleFormat_U8Planar  = 5, WMEDIASampleFormat_S16Planar = 6,
    WMEDIASampleFormat_S32Planar = 7, WMEDIASampleFormat_F32Planar = 8
} WMEDIASampleFormat;

typedef uint32_t WMEDIAChunkFlags;
static const WMEDIAChunkFlags WMEDIAChunkFlags_Key           = 0x01;
static const WMEDIAChunkFlags WMEDIAChunkFlags_DecodeOnly    = 0x02; /* decode, produce no output (pre-roll) */
static const WMEDIAChunkFlags WMEDIAChunkFlags_Discontinuity = 0x04; /* tier 2: timestamps restart here */
static const WMEDIAChunkFlags WMEDIAChunkFlags_Protected     = 0x08; /* reserved */
/* on encoder output only: */
static const WMEDIAChunkFlags WMEDIAChunkFlags_ConfigChanged = 0x10; /* GetDecoderConfig has new data */

/* One access unit. The same struct feeds a tier-1 decoder and a tier-2 track. Packaging is
   the WebCodecs registry's: length-prefixed NAL units when the config has a description,
   Annex B when it has none; one VP8/VP9 frame or superframe; one AV1 temporal unit; one raw
   AAC block or ADTS frame; one Opus packet (WC §2.6). The host converts for its backend. */
typedef struct WMEDIAEncodedChunk {
    const WMEDIAChainedStruct* nextInChain;   /* reserved: WMEDIASType_ChunkEncryption */
    const void* data;
    size_t size;
    WMEDIAChunkFlags flags;
    int64_t timestamp;          /* presentation, µs */
    int64_t decodeTimestamp;    /* µs or WMEDIA_TIME_NONE; decoders ignore it, a track checks order with it */
    uint64_t duration;          /* µs; 0 = unknown */
    uint64_t userData;          /* returned with every output made from this chunk (WC §8.3 item 7) */
} WMEDIAEncodedChunk;

typedef uint32_t WMEDIAVideoDecoderFlags;
static const WMEDIAVideoDecoderFlags WMEDIAVideoDecoderFlags_OptimizeForLatency = 0x01;

typedef enum WMEDIAOutputRequest {
    WMEDIAOutputRequest_Any           = 1,   /* host's native output; may be Opaque */
    WMEDIAOutputRequest_GpuImportable = 2,   /* must work with GetExternalImage; CopyTo may be slow */
    WMEDIAOutputRequest_CpuReadable   = 3    /* must work with CopyTo in the frame's own format */
} WMEDIAOutputRequest;

typedef struct WMEDIAVideoDecoderConfig {
    const WMEDIAChainedStruct* nextInChain;   /* reserved: WMEDIASType_GpuAffinity */
    WMEDIAStringView codec;                   /* "avc1.64002A", "hvc1.1.6.L120.B0", "vp09.00.40.08", "av01.0.08M.08", "vp8" */
    const void* description;                  /* avcC, hvcC, av1C, or NULL (WC §2.6) */
    size_t descriptionSize;
    uint32_t codedWidth, codedHeight;         /* 0 = unknown */
    uint32_t displayAspectWidth, displayAspectHeight;  /* 0 = square pixels */
    WMEDIAColorSpace colorSpace;              /* overrides in-band values where specified */
    WMEDIAHardwarePreference hardware;
    WMEDIAVideoDecoderFlags flags;
    uint32_t rotation;                        /* 0, 90, 180, 270; copied to output frames */
    WMEDIABool flip;
    uint32_t maxReorderFrames;                /* upper bound the guest knows, or WMEDIA_REORDER_UNKNOWN */
    WMEDIAOutputRequest output;
    uint32_t reserved;
} WMEDIAVideoDecoderConfig;

typedef struct WMEDIAAudioDecoderConfig {
    const WMEDIAChainedStruct* nextInChain;
    WMEDIAStringView codec;                   /* "mp4a.40.2", "opus", "flac", "vorbis", "mp3", "pcm-f32" */
    const void* description;                  /* AudioSpecificConfig, OpusHead, fLaC+STREAMINFO, Xiph headers, or NULL */
    size_t descriptionSize;
    uint32_t sampleRate;                      /* ignored where the registry says so (WC §2.3) */
    uint32_t channelCount;
} WMEDIAAudioDecoderConfig;
```

Rules that follow from the registry and are part of the contract:

- The audio decoder trims priming samples and moves the first output timestamp forward, as
  the 2026 WebCodecs drafts do: Opus from `OpusHead` pre-skip, MP3 from an Info/Xing header,
  AAC none unless signalled in-band (WC §2.3). Native hosts do the same (APL §4:
  `PrimeInfo.leadingFrames`).
- Channel order is the bitstream's; no reordering (WC §4).
- A decoder must support the exact profile, level and constraint bits of the string
  (WC §2.5).

### 3.3 Global and instance (13 functions)

```c
typedef enum WMEDIAFeatureName {
    WMEDIAFeatureName_VideoDecode          = 0x01,
    WMEDIAFeatureName_AudioDecode          = 0x02,
    WMEDIAFeatureName_VideoEncode          = 0x03,
    WMEDIAFeatureName_AudioEncode          = 0x04,
    WMEDIAFeatureName_AudioOutput          = 0x05,
    WMEDIAFeatureName_FrameReadback        = 0x06,  /* VideoFrameCopyTo in the frame's own format */
    WMEDIAFeatureName_FrameReadbackRGBA    = 0x07,  /* ... converted to RGBA/BGRA */
    WMEDIAFeatureName_FrameExternalImage   = 0x08,  /* GetExternalImage: the embedder wired wasmer-webgpu */
    WMEDIAFeatureName_HardwareDecode       = 0x09,
    WMEDIAFeatureName_HostSoftwareDecode   = 0x0A,
    WMEDIAFeatureName_NonDestructiveDrain  = 0x0B,
    WMEDIAFeatureName_TransparentRecovery  = 0x0C,  /* host replays the GOP after session loss */
    WMEDIAFeatureName_DroppedChunkErrors   = 0x0D,  /* a bad chunk can be dropped without a key frame */
    WMEDIAFeatureName_AudioStartAtTime     = 0x0E,
    WMEDIAFeatureName_EncoderSvc           = 0x0F,
    WMEDIAFeatureName_Renderer             = 0x10,  /* tier 2 */
    WMEDIAFeatureName_RendererFrames       = 0x11,
    WMEDIAFeatureName_RendererLayer        = 0x12,
    WMEDIAFeatureName_RendererPitch        = 0x13,  /* rate != 1 with pitch preserved */
    WMEDIAFeatureName_RendererStartAtTime  = 0x14,
    WMEDIAFeatureName_VideoLayers          = 0x18,  /* some window can host a layer */
    WMEDIAFeatureName_LayerPresentFrame    = 0x19,  /* tier-1 frames on a layer */
    WMEDIAFeatureName_LayerReadback        = 0x1A,  /* AcquireFrame while the target is a layer */
    WMEDIAFeatureName_LayerDeferredCommit  = 0x1B,  /* geometry applied with the surface's next present */
    WMEDIAFeatureName_LayerOverlay         = 0x1C,  /* zIndex >= 0: above the guest surface */
    WMEDIAFeatureName_LayerHdr             = 0x1D,  /* the system tone-maps PQ/HLG on the layer */
    /* 0x40-0x4F reserved, section 2.2 */
    WMEDIAFeatureName_Force32 = 0x7FFFFFFF
} WMEDIAFeatureName;

typedef uint64_t WMEDIAEventClass;
static const WMEDIAEventClass WMEDIAEventClass_System     = 0x01;  /* cannot be turned off */
static const WMEDIAEventClass WMEDIAEventClass_CodecFlow  = 0x02;  /* CodecDequeue, CodecStalled */
static const WMEDIAEventClass WMEDIAEventClass_AudioFlow  = 0x04;  /* AudioOutputWritable, AudioOutputUnderrun */
static const WMEDIAEventClass WMEDIAEventClass_RenderFlow = 0x08;  /* TrackWritable, RendererFrameAvailable */

typedef struct WMEDIAInstanceDescriptor {
    const WMEDIAChainedStruct* nextInChain;
    uint32_t abiVersion;                         /* WMEDIA_ABI_VERSION */
    size_t requiredFeatureCount;
    const WMEDIAFeatureName* requiredFeatures;
    WMEDIAEventClass eventMask;                  /* INIT: all classes */
} WMEDIAInstanceDescriptor;

typedef enum WMEDIAHostKind {
    WMEDIAHostKind_Native = 1, WMEDIAHostKind_Browser = 2, WMEDIAHostKind_Headless = 3
} WMEDIAHostKind;

typedef struct WMEDIAInstanceInfo {
    WMEDIAHostKind hostKind;
    uint32_t abiVersion;                 /* the host's newest */
    uint32_t maxPendingEvents;
    uint32_t maxChunkBytes;              /* a larger chunk is LimitExceeded */
    uint32_t minHeldFrames;              /* every video decoder promises at least this many (>= 4) */
    uint32_t maxTracksPerKind;           /* tier 2; 1 in v0 */
    uint32_t reserved[2];
} WMEDIAInstanceInfo;

typedef enum WMEDIASupportUsage {
    WMEDIASupportUsage_Decode         = 1,
    WMEDIASupportUsage_Encode         = 2,
    WMEDIASupportUsage_RendererFrames = 3,
    WMEDIASupportUsage_RendererLayer  = 4
} WMEDIASupportUsage;

typedef struct WMEDIASupportQuery {
    const WMEDIAChainedStruct* nextInChain;      /* reserved: key system configuration */
    WMEDIASupportUsage usage;
    WMEDIAMediaKind kind;
    WMEDIAStringView codec;
    uint32_t width, height;                      /* video; 0 = unspecified */
    uint32_t framerate;                          /* thousandths of a hertz; 0 = unspecified */
    uint32_t sampleRate, channelCount;           /* audio */
    WMEDIAColorSpace colorSpace;                 /* ask for PQ/HLG with transfer 16/18 */
    WMEDIAHardwarePreference hardware;
    uint64_t bitrate;                            /* bits/s; 0 = unspecified */
} WMEDIASupportQuery;

typedef enum WMEDIASupportClass {
    WMEDIASupportClass_None         = 1,
    WMEDIASupportClass_Hardware     = 2,   /* OS or GPU decoder */
    WMEDIASupportClass_HostSoftware = 3,   /* host-provided software, native or Wasm */
    WMEDIASupportClass_Unknown      = 4    /* supported; the host cannot tell which (a browser, WC §6.2) */
} WMEDIASupportClass;

typedef uint32_t WMEDIASupportFlags;
static const WMEDIASupportFlags WMEDIASupportFlags_Smooth          = 0x01;
static const WMEDIASupportFlags WMEDIASupportFlags_PowerEfficient  = 0x02;
static const WMEDIASupportFlags WMEDIASupportFlags_ZeroCopyImport  = 0x04; /* frames reach WebGPU with no CPU copy */
static const WMEDIASupportFlags WMEDIASupportFlags_Readable        = 0x08; /* CopyTo works on its frames */
static const WMEDIASupportFlags WMEDIASupportFlags_SystemComposited = 0x10; /* layer usage: a system layer, not a host blit */
static const WMEDIASupportFlags WMEDIASupportFlags_HdrOutput       = 0x20;

typedef struct WMEDIASupport {
    WMEDIASupportClass supportClass;
    WMEDIASupportFlags flags;
    uint32_t maxInstances;                       /* 0 = unknown */
    uint32_t maxWidth, maxHeight;                /* 0 = unknown */
    uint32_t reserved;
} WMEDIASupport;

uint32_t     wmediaGetVersion(void);
WMEDIABool   wmediaHasFeature(WMEDIAFeatureName feature);
WMEDIAStatus wmediaGetFeatures(size_t capacity, WMEDIAFeatureName* features, size_t* count);
WMEDIAStatus wmediaCreateInstance(const WMEDIAInstanceDescriptor* descriptor, WMEDIAInstance* instance);

void         wmediaInstanceDestroy(WMEDIAInstance instance);
WMEDIAStatus wmediaInstanceGetInfo(WMEDIAInstance instance, WMEDIAInstanceInfo* info);
WMEDIAStatus wmediaInstancePollEvents(WMEDIAInstance instance, void* buffer, size_t capacity, size_t* written);
WMEDIAStatus wmediaInstanceWaitEvents(WMEDIAInstance instance, uint64_t timeout, uint32_t* reasons);
WMEDIAStatus wmediaInstanceWake(WMEDIAInstance instance);
WMEDIAStatus wmediaInstanceSetEventMask(WMEDIAInstance instance, WMEDIAEventClass mask);
WMEDIAStatus wmediaInstanceGetTime(WMEDIAInstance instance, uint64_t* time);
WMEDIAStatus wmediaInstanceQuerySupport(WMEDIAInstance instance, size_t count,
                                        const WMEDIASupportQuery* queries, uint64_t tag);
WMEDIAStatus wmediaInstanceGetSupport(WMEDIAInstance instance, const WMEDIASupportQuery* query,
                                      WMEDIASupport* support);
```

| Function | Blocks | Specific statuses and behaviour |
|---|---|---|
| `wmediaGetVersion` | no | 0 on a host older than every version |
| `wmediaHasFeature`, `wmediaGetFeatures` | no | A feature is "the host can do it and the embedder allows it" (SIB §1). List getter pattern 1 (SIB §2) |
| `wmediaCreateInstance` | no | `Unsupported`: other ABI version, or a required feature is missing. `LimitExceeded`. A host with no backend at all still succeeds: absence is a runtime answer (NAU §5.1) |
| `wmediaInstanceDestroy` | no | Destroys every object made on it; pending requests complete `Cancelled` and are dropped with the queue |
| `wmediaInstancePollEvents` | no | Buffer 8-aligned, capacity >= `WMEDIA_MAX_EVENT_SIZE`, else `InvalidArgument`. Copies whole records, oldest first |
| `wmediaInstanceWaitEvents` | **blocks** | `reasons`: `Events = 1`, `Woken = 2`, `Interrupted = 4`, 0 = timeout (`GUI/include/wasmer/gui.h:1018-1032`). In a browser one call parks at most 8 ms unless the embedder enabled suspending waits (SIB §3a) |
| `wmediaInstanceWake` | no | Sticky until taken |
| `wmediaInstanceGetTime` | no | The WASI monotonic clock where the host can; the same clock as `wguiInstanceGetTime` (`GUI/include/wasmer/gui.h:2343-2348`). The embedder passes one clock to both contexts [I] |
| `wmediaInstanceQuerySupport` | no | Accepts up to 64 queries; answers arrive as `SupportAnswer` records, then one `RequestCompleted(tag)`. `LimitExceeded` if the queue cannot hold the completion |
| `wmediaInstanceGetSupport` | no | Answers from the instance's cache. `Pending`: not cached; a probe was started and `SupportChanged` will be queued. Never probes synchronously |

The two support functions exist because `supportsTypeAndCodecs` is synchronous in WebCore
(`WK/platform/graphics/MediaPlayer.h:114-127`, NAU §2.1 row 1) while a browser can only
answer by promise and one config at a time (WC §8.3 item 4). A consumer warms the cache once
with the strings its demuxers produce. Answers are advisory (PRI §13 item 9) and already
filtered by policy (LNX §8 item 16). `RendererLayer` and `RendererFrames` usages let a host
say "this codec only through the element pipeline" (section 8.5).

### 3.4 Video decoder (7) and audio decoder (7)

```c
typedef struct WMEDIAVideoDecoderDescriptor {
    const WMEDIAChainedStruct* nextInChain;
    WMEDIAStringView label;
    uint32_t maxQueuedChunks;     /* bound of the input queue; 0 = host default (16) */
    uint32_t maxHeldFrames;       /* wish; 0 = host default. The granted number is in CodecConfigured */
} WMEDIAVideoDecoderDescriptor;

typedef struct WMEDIAAudioDecoderDescriptor {
    const WMEDIAChainedStruct* nextInChain;
    WMEDIAStringView label;
    uint32_t maxQueuedChunks;     /* 0 = host default (32) */
    uint32_t maxHeldData;         /* 0 = host default (64) */
} WMEDIAAudioDecoderDescriptor;

typedef enum WMEDIACodecStateValue {
    WMEDIACodecStateValue_Unconfigured = 1,
    WMEDIACodecStateValue_Configured   = 2,
    WMEDIACodecStateValue_Closed       = 3
} WMEDIACodecStateValue;

typedef struct WMEDIACodecState {
    WMEDIACodecStateValue state;
    uint32_t epoch;               /* bumped by Reset */
    uint32_t queuedChunks;        /* accepted, not yet handed to the codec (decodeQueueSize) */
    uint32_t queuedBytes;
    uint32_t pendingOutputs;      /* inside the codec or its reorder buffer */
    uint32_t heldOutputs;         /* frames / audio data / chunks delivered and not closed or taken */
    uint32_t maxHeldOutputs;
    WMEDIASupportClass supportClass;
    WMEDIABool keyRequired;
    WMEDIABool stalled;           /* output stopped because heldOutputs == maxHeldOutputs */
} WMEDIACodecState;

WMEDIAStatus wmediaInstanceCreateVideoDecoder(WMEDIAInstance instance,
                 const WMEDIAVideoDecoderDescriptor* descriptor, WMEDIAVideoDecoder* decoder);
WMEDIAStatus wmediaVideoDecoderConfigure(WMEDIAVideoDecoder decoder, const WMEDIAVideoDecoderConfig* config);
WMEDIAStatus wmediaVideoDecoderDecode(WMEDIAVideoDecoder decoder, const WMEDIAEncodedChunk* chunk);
WMEDIAStatus wmediaVideoDecoderDrain(WMEDIAVideoDecoder decoder, uint64_t tag);
WMEDIAStatus wmediaVideoDecoderReset(WMEDIAVideoDecoder decoder);
WMEDIAStatus wmediaVideoDecoderGetState(WMEDIAVideoDecoder decoder, WMEDIACodecState* state);
void         wmediaVideoDecoderDestroy(WMEDIAVideoDecoder decoder);

WMEDIAStatus wmediaInstanceCreateAudioDecoder(WMEDIAInstance instance,
                 const WMEDIAAudioDecoderDescriptor* descriptor, WMEDIAAudioDecoder* decoder);
WMEDIAStatus wmediaAudioDecoderConfigure(WMEDIAAudioDecoder decoder, const WMEDIAAudioDecoderConfig* config);
WMEDIAStatus wmediaAudioDecoderDecode(WMEDIAAudioDecoder decoder, const WMEDIAEncodedChunk* chunk);
WMEDIAStatus wmediaAudioDecoderDrain(WMEDIAAudioDecoder decoder, uint64_t tag);
WMEDIAStatus wmediaAudioDecoderReset(WMEDIAAudioDecoder decoder);
WMEDIAStatus wmediaAudioDecoderGetState(WMEDIAAudioDecoder decoder, WMEDIACodecState* state);
void         wmediaAudioDecoderDestroy(WMEDIAAudioDecoder decoder);
```

| Function | Blocks | Specific statuses and behaviour |
|---|---|---|
| `...CreateVideoDecoder` / `...CreateAudioDecoder` | no | `Denied` (policy), `LimitExceeded` (decoder count). Creates no OS session yet |
| `...Configure` | no | An ordered control message (PRI §15a). Synchronous checks only: malformed codec string or description is `InvalidArgument`; `Closed` state is `InvalidState`; `LimitExceeded` if the queue cannot hold the result. The outcome is one `CodecConfigured` record. Allowed on a configured decoder (section 5.3) |
| `...Decode` | no | Copies the chunk before returning. `WouldBlock`: input queue full (section 4.4). `KeyRequired`: a key chunk is required and `flags` lacks `Key`. `InvalidState`: not configured. `LimitExceeded`: chunk larger than `maxChunkBytes`. `Lost`: the decoder is closed after an error |
| `...Drain` | no | `InvalidState` if not configured; `LimitExceeded` if the completion cannot be queued. Completes as `RequestCompleted(tag, kind = DecoderDrain)` after every pending output record. Never the word "flush" (PRI Implications 2) |
| `...Reset` | no | Takes effect at once (section 5.2). Pending drains complete `Cancelled` |
| `...GetState` | no | Answered from what the host last knew, without waiting for the backend |
| `...Destroy` | no | Reset, then closes the handle. Frames already delivered stay valid until closed |

### 3.5 Video encoder (10) and audio encoder (9)

```c
typedef enum WMEDIABitrateMode  { WMEDIABitrateMode_Variable = 1, WMEDIABitrateMode_Constant = 2, WMEDIABitrateMode_Quantizer = 3 } WMEDIABitrateMode;
typedef enum WMEDIALatencyMode  { WMEDIALatencyMode_Quality = 1, WMEDIALatencyMode_Realtime = 2 } WMEDIALatencyMode;
typedef enum WMEDIAScalability  { WMEDIAScalability_None = 1, WMEDIAScalability_L1T2 = 2, WMEDIAScalability_L1T3 = 3 } WMEDIAScalability;
typedef enum WMEDIABitstreamFormat {
    WMEDIABitstreamFormat_Container = 1,  /* avc/hevc: length-prefixed + description; aac: raw; opus: packets */
    WMEDIABitstreamFormat_Elementary = 2  /* avc/hevc: Annex B; aac: ADTS; opus: ogg */
} WMEDIABitstreamFormat;
typedef enum WMEDIAAlphaOption  { WMEDIAAlphaOption_Discard = 1, WMEDIAAlphaOption_Keep = 2 } WMEDIAAlphaOption;
typedef enum WMEDIAContentHint  { WMEDIAContentHint_None = 1, WMEDIAContentHint_Motion = 2, WMEDIAContentHint_Detail = 3, WMEDIAContentHint_Text = 4 } WMEDIAContentHint;

typedef struct WMEDIAVideoEncoderConfig {     /* WebCodecs VideoEncoderConfig (WC §2.2) */
    const WMEDIAChainedStruct* nextInChain;   /* per-codec options, registry style */
    WMEDIAStringView codec;                   /* profile is exact, level an upper bound (WC §2.5) */
    uint32_t width, height;                   /* the encoder scales frames of another visible size */
    uint32_t displayWidth, displayHeight;     /* 0 = same */
    uint32_t framerate;                       /* thousandths of a hertz; 0 = unknown */
    uint32_t keyFrameInterval;                /* frames; 0 = host default. Not in WebCodecs; every backend has it (APL §3) */
    uint64_t bitrate;                         /* bits/s; 0 = host default */
    WMEDIAHardwarePreference hardware;
    WMEDIABitrateMode bitrateMode;
    WMEDIALatencyMode latencyMode;
    WMEDIAScalability scalability;
    WMEDIABitstreamFormat format;
    WMEDIAAlphaOption alpha;
    WMEDIAContentHint contentHint;
    WMEDIAColorSpace colorSpace;
    uint32_t maxQueuedFrames;                 /* 0 = host default (4) */
    uint32_t maxHeldChunks;                   /* output chunks not yet taken; 0 = host default (32) */
} WMEDIAVideoEncoderConfig;

typedef uint32_t WMEDIAEncodeFlags;
static const WMEDIAEncodeFlags WMEDIAEncodeFlags_KeyFrame = 0x01;

typedef struct WMEDIAVideoEncodeOptions {
    const WMEDIAChainedStruct* nextInChain;
    WMEDIAEncodeFlags flags;
    uint32_t quantizer;                       /* WMEDIA_QUANTIZER_NONE, or 0-51 (avc, hevc), 0-255 (vp9, av1) */
    uint64_t userData;                        /* returned on the chunk record */
} WMEDIAVideoEncodeOptions;

typedef struct WMEDIAEncoderRates { uint64_t bitrate; uint32_t framerate; uint32_t reserved; } WMEDIAEncoderRates;

typedef struct WMEDIAAudioEncoderConfig {     /* WebCodecs AudioEncoderConfig (WC §2.3) */
    const WMEDIAChainedStruct* nextInChain;   /* opus: frameDuration, complexity, fec, dtx; flac: blockSize, compressLevel */
    WMEDIAStringView codec;
    uint32_t sampleRate, channelCount;
    uint64_t bitrate;
    WMEDIABitrateMode bitrateMode;            /* Variable or Constant */
    WMEDIABitstreamFormat format;
    uint32_t maxQueuedData;                   /* 0 = host default (16) */
    uint32_t maxHeldChunks;                   /* 0 = host default (64) */
} WMEDIAAudioEncoderConfig;

WMEDIAStatus wmediaInstanceCreateVideoEncoder(WMEDIAInstance instance, const char* label, size_t labelLength, WMEDIAVideoEncoder* encoder);
WMEDIAStatus wmediaVideoEncoderConfigure(WMEDIAVideoEncoder encoder, const WMEDIAVideoEncoderConfig* config);
WMEDIAStatus wmediaVideoEncoderEncode(WMEDIAVideoEncoder encoder, WMEDIAVideoFrame frame, const WMEDIAVideoEncodeOptions* options);
WMEDIAStatus wmediaVideoEncoderSetRates(WMEDIAVideoEncoder encoder, const WMEDIAEncoderRates* rates);
WMEDIAStatus wmediaVideoEncoderTakeChunk(WMEDIAVideoEncoder encoder, void* buffer, size_t capacity, size_t* size);
WMEDIAStatus wmediaVideoEncoderGetDecoderConfig(WMEDIAVideoEncoder encoder,
                 char* codec, size_t codecCapacity, size_t* codecLength,
                 void* description, size_t descriptionCapacity, size_t* descriptionSize);
WMEDIAStatus wmediaVideoEncoderDrain(WMEDIAVideoEncoder encoder, uint64_t tag);
WMEDIAStatus wmediaVideoEncoderReset(WMEDIAVideoEncoder encoder);
WMEDIAStatus wmediaVideoEncoderGetState(WMEDIAVideoEncoder encoder, WMEDIACodecState* state);
void         wmediaVideoEncoderDestroy(WMEDIAVideoEncoder encoder);

WMEDIAStatus wmediaInstanceCreateAudioEncoder(WMEDIAInstance instance, const char* label, size_t labelLength, WMEDIAAudioEncoder* encoder);
WMEDIAStatus wmediaAudioEncoderConfigure(WMEDIAAudioEncoder encoder, const WMEDIAAudioEncoderConfig* config);
WMEDIAStatus wmediaAudioEncoderEncode(WMEDIAAudioEncoder encoder, WMEDIAAudioData data, uint64_t userData);
WMEDIAStatus wmediaAudioEncoderTakeChunk(WMEDIAAudioEncoder encoder, void* buffer, size_t capacity, size_t* size);
WMEDIAStatus wmediaAudioEncoderGetDecoderConfig(WMEDIAAudioEncoder encoder,
                 char* codec, size_t codecCapacity, size_t* codecLength,
                 void* description, size_t descriptionCapacity, size_t* descriptionSize);
WMEDIAStatus wmediaAudioEncoderDrain(WMEDIAAudioEncoder encoder, uint64_t tag);
WMEDIAStatus wmediaAudioEncoderReset(WMEDIAAudioEncoder encoder);
WMEDIAStatus wmediaAudioEncoderGetState(WMEDIAAudioEncoder encoder, WMEDIACodecState* state);
void         wmediaAudioEncoderDestroy(WMEDIAAudioEncoder encoder);
```

| Function | Blocks | Specific statuses and behaviour |
|---|---|---|
| `...Create...Encoder` | no | `Denied` (policy `encoders`), `LimitExceeded` |
| `...Configure` | no | Ordered; outcome in `CodecConfigured`. Transient "encoder not available now" is retried by the host before it reports (APL Implications 18) |
| `...Encode` | no | The host takes its own reference to the frame or audio data, so the caller may close at once (WC §1.2). `WouldBlock`: input full, or `heldOutputs == maxHeldOutputs` (chunks not taken). `InvalidState`. `Opaque`: the frame cannot be an encoder input. `InvalidArgument`: rotation or flip differs from the first frame's (WC §1.2) |
| `wmediaVideoEncoderSetRates` | no | Takes effect on the next frame, no drain (PRI Implications 20; `WK/platform/VideoEncoder.h:83`). `Unsupported` in `Quantizer` mode |
| `...TakeChunk` | no | Copies the bytes of the oldest `EncodedChunkOutput` record not yet taken and frees its slot. `BufferTooSmall` writes `size` only (blob pattern 2, SIB §2). `NotFound`: nothing to take. Records and takes are in the same order |
| `...GetDecoderConfig` | no | The codec string as produced (actual level) and the description bytes. Valid after a chunk record with `ConfigChanged`. Either capacity may be 0 to read the lengths. `NotFound` before the first chunk |
| `...Drain` | no | Emits everything pending, then `RequestCompleted(tag, kind = EncoderDrain)`. Does not force a key frame (WC §1.5) |
| `...Reset` | no | Discards queued input and untaken chunks; epoch + 1; keeps the configuration |

Encoded bytes are not put in records because a record is at most 8 KiB (SIB §2); a chunk
record announces, `TakeChunk` copies. No handle type is needed for a chunk.

### 3.6 Video frame (7) and audio data (5)

```c
typedef uint32_t WMEDIAVideoFrameFlags;
static const WMEDIAVideoFrameFlags WMEDIAVideoFrameFlags_Readable      = 0x01; /* CopyTo works */
static const WMEDIAVideoFrameFlags WMEDIAVideoFrameFlags_Importable    = 0x02; /* GetExternalImage works */
static const WMEDIAVideoFrameFlags WMEDIAVideoFrameFlags_GpuBacked     = 0x04; /* a native surface or browser VideoFrame, not CPU planes */
static const WMEDIAVideoFrameFlags WMEDIAVideoFrameFlags_Hardware      = 0x08;
static const WMEDIAVideoFrameFlags WMEDIAVideoFrameFlags_HasAlpha      = 0x10;
static const WMEDIAVideoFrameFlags WMEDIAVideoFrameFlags_HdrMetadata   = 0x20;
static const WMEDIAVideoFrameFlags WMEDIAVideoFrameFlags_Protected     = 0x40; /* reserved */

typedef struct WMEDIAVideoFrameInfo {
    int64_t  timestamp;                 /* µs, copied from the chunk */
    uint64_t duration;                  /* µs; 0 = unknown */
    uint64_t userData;
    uint32_t codedWidth, codedHeight;
    uint32_t visibleX, visibleY, visibleWidth, visibleHeight;
    uint32_t displayWidth, displayHeight;   /* after aspect ratio and rotation */
    WMEDIAPixelFormat format;
    WMEDIAVideoFrameFlags flags;
    WMEDIAColorSpace colorSpace;
    uint32_t rotation;                  /* degrees clockwise, applied before flip (WC §3.1) */
    WMEDIABool flip;
    uint32_t bitDepth;                  /* 8, 10, 12 */
    float    yuvToRgb[12];              /* 3x4, row-major: RGB' = M * [Y U V 1] on normalized samples; range and bit depth folded in (OUT Implications 7) */
    uint8_t  masteringDisplay[24];      /* SMPTE ST 2086 payload, valid with HdrMetadata (APL §2.5) */
    uint8_t  contentLightLevel[4];
    uint32_t reserved;
} WMEDIAVideoFrameInfo;

typedef struct WMEDIAPlaneLayout { uint32_t offset; uint32_t stride; uint32_t rows; uint32_t reserved; } WMEDIAPlaneLayout;

typedef struct WMEDIAVideoCopyOptions {
    const WMEDIAChainedStruct* nextInChain;
    WMEDIAPixelFormat format;           /* 0 = the frame's own; else RGBA, RGBX, BGRA or BGRX */
    uint32_t x, y, width, height;       /* source rectangle; all 0 = the visible rectangle */
    uint32_t planeCount;                /* 0 = tightly packed default layout */
    WMEDIAPlaneLayout planes[4];        /* caller-chosen offset and stride per plane */
    uint32_t colorSpace;                /* RGB target: 1 srgb, 2 display-p3 */
    uint32_t reserved;
} WMEDIAVideoCopyOptions;

typedef struct WMEDIAVideoFrameInit {   /* a frame made from guest pixels */
    const WMEDIAChainedStruct* nextInChain;
    WMEDIAPixelFormat format;           /* any CPU format above except Opaque */
    uint32_t codedWidth, codedHeight;
    uint32_t visibleX, visibleY, visibleWidth, visibleHeight;   /* all 0 = whole frame */
    uint32_t displayWidth, displayHeight;                       /* 0 = visible size */
    uint32_t planeCount;                /* 0 = tightly packed */
    WMEDIAPlaneLayout planes[4];
    int64_t  timestamp;
    uint64_t duration;
    uint64_t userData;
    WMEDIAColorSpace colorSpace;
    uint32_t rotation;
    WMEDIABool flip;
    uint32_t reserved;
} WMEDIAVideoFrameInit;

WMEDIAStatus wmediaInstanceCreateVideoFrame(WMEDIAInstance instance, const WMEDIAVideoFrameInit* init,
                 const void* data, size_t size, WMEDIAVideoFrame* frame);
WMEDIAStatus wmediaVideoFrameGetInfo(WMEDIAVideoFrame frame, WMEDIAVideoFrameInfo* info);
WMEDIAStatus wmediaVideoFrameGetCopyLayout(WMEDIAVideoFrame frame, const WMEDIAVideoCopyOptions* options,
                 WMEDIAPlaneLayout planes[4], uint32_t* planeCount, size_t* size);
WMEDIAStatus wmediaVideoFrameCopyTo(WMEDIAVideoFrame frame, const WMEDIAVideoCopyOptions* options,
                 void* buffer, size_t capacity, size_t* size);
WMEDIAStatus wmediaVideoFrameGetExternalImage(WMEDIAVideoFrame frame, uint64_t* image);
WMEDIAStatus wmediaVideoFrameClone(WMEDIAVideoFrame frame, WMEDIAVideoFrame* clone);
void         wmediaVideoFrameClose(WMEDIAVideoFrame frame);

typedef struct WMEDIAAudioDataInfo {
    int64_t  timestamp;                 /* µs, after priming was trimmed */
    uint64_t duration;                  /* µs */
    uint64_t userData;
    uint64_t channelMask;               /* SMPTE order bits; 0 = unknown */
    uint32_t frameCount;
    uint32_t sampleRate;                /* HE-AAC outputs twice the configured rate (WC §4) */
    uint32_t channelCount;
    WMEDIASampleFormat format;
} WMEDIAAudioDataInfo;

typedef struct WMEDIAAudioCopyOptions {
    WMEDIASampleFormat format;          /* 0 = the data's own; F32Planar and F32 are always supported */
    uint32_t planeIndex;                /* planar formats: the channel; interleaved: 0 */
    uint32_t frameOffset;
    uint32_t frameCount;                /* 0 = to the end */
} WMEDIAAudioCopyOptions;

typedef struct WMEDIAAudioDataInit {
    const WMEDIAChainedStruct* nextInChain;
    WMEDIASampleFormat format;
    uint32_t sampleRate, channelCount, frameCount;
    uint64_t channelMask;
    int64_t  timestamp;
    uint64_t userData;
} WMEDIAAudioDataInit;

WMEDIAStatus wmediaInstanceCreateAudioData(WMEDIAInstance instance, const WMEDIAAudioDataInit* init,
                 const void* data, size_t size, WMEDIAAudioData* audioData);
WMEDIAStatus wmediaAudioDataGetInfo(WMEDIAAudioData audioData, WMEDIAAudioDataInfo* info);
WMEDIAStatus wmediaAudioDataCopyTo(WMEDIAAudioData audioData, const WMEDIAAudioCopyOptions* options,
                 void* buffer, size_t capacity, size_t* size);
WMEDIAStatus wmediaAudioDataClone(WMEDIAAudioData audioData, WMEDIAAudioData* clone);
void         wmediaAudioDataClose(WMEDIAAudioData audioData);
```

| Function | Blocks | Specific statuses and behaviour |
|---|---|---|
| `wmediaInstanceCreateVideoFrame` | no | Copies the pixels during the call. `LimitExceeded`: frame bytes budget or `max_coded_pixels`. The frame is `Readable`, `Importable` (the host uploads its planes), not `GpuBacked` |
| `wmediaVideoFrameGetInfo` | no | Works on every live frame, including `Opaque` ones |
| `wmediaVideoFrameGetCopyLayout` | no | `allocationSize()` plus the layout that `CopyTo` would use. `Unsupported`: conversion not offered (ask the features). `Opaque` |
| `wmediaVideoFrameCopyTo` | **blocks** (bounded: one frame read-back) | `BufferTooSmall`, `Unsupported`, `Opaque`, `Lost` (backing gone with its device), `Denied` (policy `frame_readback`). Native: a map or download of the surface. Browser: the guest thread parks while the host-owned media worker runs `VideoFrame.copyTo` into host memory, then copies into the guest buffer; no promise reaches the guest and no JSPI is needed (section 8.3) |
| `wmediaVideoFrameGetExternalImage` | no | Returns the token wasmer-webgpu accepts (section 6). `Unsupported`: the embedder did not wire wasmer-webgpu. `Opaque`: frame not importable. The same frame always returns the same token |
| `wmediaVideoFrameClone` | no | A second handle to the same backing. `LimitExceeded` (handle count) |
| `wmediaVideoFrameClose` | no | Drops this handle. The backing returns to its decoder when the last handle is closed **and** the GPU work that used it is done (section 6.3) |
| `wmediaInstanceCreateAudioData` | no | Copies during the call; interleaved or planar per `format` |
| `wmediaAudioDataCopyTo` | no | Synchronous, as in WebCodecs (WC §4). `BufferTooSmall`, `Unsupported` (conversion) |

`VideoFrameCopyTo` is the one deliberate departure from "results arrive as records": a
synchronous, bounded, blocking copy. The alternative keeps a guest pointer across calls or
adds a staging round trip; gui has two blocking imports of its own
(`GUI/src/abi/imports.gen.rs:16,21`).

### 3.7 Audio output (11)

```c
typedef enum WMEDIAAudioLatencyHint {
    WMEDIAAudioLatencyHint_Playback = 1,      /* default: large ring, power saving */
    WMEDIAAudioLatencyHint_Balanced = 2,
    WMEDIAAudioLatencyHint_Interactive = 3    /* one or two device periods */
} WMEDIAAudioLatencyHint;

typedef enum WMEDIAAudioCategory {            /* host policy input: session category, sleep prevention (NAU §2.1 row 21) */
    WMEDIAAudioCategory_Media = 1, WMEDIAAudioCategory_Communication = 2, WMEDIAAudioCategory_Effects = 3
} WMEDIAAudioCategory;

typedef enum WMEDIAAudioOutputState {
    WMEDIAAudioOutputState_Paused      = 1,   /* not consuming the ring; the state after creation */
    WMEDIAAudioOutputState_Running     = 2,
    WMEDIAAudioOutputState_Blocked     = 3,   /* Start was called; the host may not play until a user gesture */
    WMEDIAAudioOutputState_Interrupted = 4,   /* another client took the device */
    WMEDIAAudioOutputState_Suspended   = 5,   /* the host suspended output (lifecycle) */
    WMEDIAAudioOutputState_Failed      = 6
} WMEDIAAudioOutputState;

typedef struct WMEDIAAudioOutputInfo {        /* the default output device, now */
    uint32_t preferredSampleRate;             /* the device's own rate; writing at it avoids a resampler */
    uint32_t maxChannelCount;
    uint32_t minRingFrames, defaultRingFrames, maxRingFrames;   /* at preferredSampleRate */
    uint32_t devicePeriodFrames;
    uint64_t outputLatency;                   /* ns, estimate */
} WMEDIAAudioOutputInfo;

typedef struct WMEDIAAudioOutputDescriptor {
    const WMEDIAChainedStruct* nextInChain;   /* reserved: WMEDIASType_AudioOutputDevice */
    WMEDIAStringView label;
    uint32_t sampleRate;                      /* 0 = preferredSampleRate; else the host resamples */
    uint32_t channelCount;                    /* 0 = 2 */
    uint64_t channelMask;                     /* 0 = default layout for channelCount */
    WMEDIASampleFormat format;                /* F32 or S16, interleaved */
    WMEDIAAudioLatencyHint latency;
    WMEDIAAudioCategory category;
    uint32_t ringFrames;                      /* 0 = host default for the hint; clamped */
    uint32_t writableThreshold;               /* free frames at which AudioOutputWritable is queued; 0 = half the ring */
    float    volume;                          /* INIT 1.0 */
    WMEDIABool muted;
    uint32_t reserved;
} WMEDIAAudioOutputDescriptor;

typedef uint32_t WMEDIAAudioPositionFlags;
static const WMEDIAAudioPositionFlags WMEDIAAudioPositionFlags_LatencyEstimated = 0x01; /* the backend cannot measure it */
static const WMEDIAAudioPositionFlags WMEDIAAudioPositionFlags_Discontinuity    = 0x02; /* device changed since the last snapshot */

typedef struct WMEDIAAudioPosition {          /* one consistent snapshot (OUT §5.2) */
    uint64_t framesWritten;                   /* accepted by the ring since creation, flushed ones included */
    uint64_t framesPlayed;                    /* have been heard: the device position minus output latency */
    uint64_t hostTime;                        /* ns: when framesPlayed was true */
    uint64_t outputLatency;                   /* ns: everything after the ring */
    uint64_t underrunFrames;                  /* silence inserted because the ring was empty */
    uint32_t underrunCount;
    WMEDIAAudioOutputState state;
    uint32_t sampleRate;                      /* frames above are in this rate: the descriptor's */
    uint32_t framesFree;
    uint32_t deviceGeneration;                /* bumps on every device change */
    WMEDIAAudioPositionFlags flags;
} WMEDIAAudioPosition;

WMEDIAStatus wmediaInstanceGetAudioOutputInfo(WMEDIAInstance instance, WMEDIAAudioOutputInfo* info);
WMEDIAStatus wmediaInstanceCreateAudioOutput(WMEDIAInstance instance,
                 const WMEDIAAudioOutputDescriptor* descriptor, WMEDIAAudioOutput* output);
WMEDIAStatus wmediaAudioOutputWrite(WMEDIAAudioOutput output, const void* frames, size_t frameCount, size_t* accepted);
WMEDIAStatus wmediaAudioOutputWriteData(WMEDIAAudioOutput output, WMEDIAAudioData audioData,
                 uint32_t frameOffset, uint32_t frameCount, uint32_t* accepted);
WMEDIAStatus wmediaAudioOutputGetPosition(WMEDIAAudioOutput output, WMEDIAAudioPosition* position);
WMEDIAStatus wmediaAudioOutputStart(WMEDIAAudioOutput output, uint64_t hostTime);
WMEDIAStatus wmediaAudioOutputPause(WMEDIAAudioOutput output);
WMEDIAStatus wmediaAudioOutputFlush(WMEDIAAudioOutput output, uint64_t* droppedFrames);
WMEDIAStatus wmediaAudioOutputSetVolume(WMEDIAAudioOutput output, float volume, WMEDIABool muted);
WMEDIAStatus wmediaAudioOutputSetWritableThreshold(WMEDIAAudioOutput output, uint32_t frames);
void         wmediaAudioOutputDestroy(WMEDIAAudioOutput output);
```

| Function | Blocks | Specific statuses and behaviour |
|---|---|---|
| `wmediaInstanceGetAudioOutputInfo` | no | `NotFound`: no output device. `Denied` (policy). The headless host always has a null device |
| `wmediaInstanceCreateAudioOutput` | no | `Denied`, `LimitExceeded`, `Unsupported` (format, channel count), `NotFound`. Created `Paused` |
| `wmediaAudioOutputWrite` | no | Accepts 0..frameCount frames; a full ring is `Success` with `accepted == 0`, not an error (PRI §15b). `Lost` after `Failed` |
| `wmediaAudioOutputWriteData` | no | Same, from a decoded handle: the host converts format, mixes channels and resamples inside the host, so decoded audio never enters guest memory. `accepted` counts source frames. `Unsupported`: channel layout it cannot map |
| `wmediaAudioOutputGetPosition` | no | Works in every state. While not `Running`, `framesPlayed` and `hostTime` stay at their last values |
| `wmediaAudioOutputStart` | no | `hostTime == WMEDIA_HOST_TIME_NOW`: at once. A future time needs `AudioStartAtTime`, else `Unsupported`. The result is a state record: `Running`, or `Blocked` when the host needs a user gesture (section 7.4) |
| `wmediaAudioOutputPause` | no | Stops consuming; keeps the ring |
| `wmediaAudioOutputFlush` | no | Drops queued frames (seek). `framesWritten` is unchanged; `droppedFrames` says how many will never play, so the guest re-anchors |
| `wmediaAudioOutputSetVolume` | no | 0.0-1.0; applied in the host after the ring |

### 3.8 Tier 2: renderer (12), track (6), video layer (5)

```c
typedef uint32_t WMEDIARendererFlags;
static const WMEDIARendererFlags WMEDIARendererFlags_PreservePitch = 0x01;  /* INIT: set */
static const WMEDIARendererFlags WMEDIARendererFlags_LowLatency    = 0x02;  /* small queues; live playback */
static const WMEDIARendererFlags WMEDIARendererFlags_PreferSystemPipeline = 0x04; /* hint: the guest intends layer mode;
                                                                             a browser host starts on the element backend */

typedef struct WMEDIARendererDescriptor {
    const WMEDIAChainedStruct* nextInChain;   /* reserved: WMEDIASType_RendererKeySystem */
    WMEDIAStringView label;
    WMEDIARendererFlags flags;
    WMEDIAAudioCategory category;
    float    volume;                          /* INIT 1.0 */
    WMEDIABool muted;
    uint64_t lowWaterDuration;                /* µs queued per track below which TrackWritable is queued; 0 = host default */
    uint64_t highWaterDuration;               /* µs queued per track above which Enqueue is WouldBlock; 0 = host default */
} WMEDIARendererDescriptor;

typedef struct WMEDIATrackDescriptor {
    const WMEDIAChainedStruct* nextInChain;   /* reserved: WMEDIASType_TrackByteStream */
    WMEDIAMediaKind kind;
    uint32_t reserved;
    const WMEDIAVideoDecoderConfig* video;    /* kind == Video: the tier-1 struct */
    const WMEDIAAudioDecoderConfig* audio;    /* kind == Audio: the tier-1 struct */
} WMEDIATrackDescriptor;

typedef struct WMEDIATrackState {
    uint32_t epoch;                           /* bumped by TrackFlush and RendererSeek */
    uint32_t queuedChunks;
    uint64_t queuedDuration;                  /* µs not yet presented */
    uint32_t queuedBytes;
    WMEDIABool writable;                      /* Enqueue would not answer WouldBlock */
    WMEDIASupportClass supportClass;
    WMEDIABool ended;                         /* EndOfStream was called and everything was presented */
} WMEDIATrackState;

typedef enum WMEDIARendererState {
    WMEDIARendererState_Paused  = 1,          /* requested rate 0 */
    WMEDIARendererState_Playing = 2,          /* the timeline is progressing */
    WMEDIARendererState_Stalled = 3,          /* requested rate != 0, timeline held: see reason */
    WMEDIARendererState_Seeking = 4,          /* Seek accepted, pre-roll not finished */
    WMEDIARendererState_Ended   = 5,          /* every track ended */
    WMEDIARendererState_Failed  = 6
} WMEDIARendererState;

typedef enum WMEDIARendererReason {
    WMEDIARendererReason_None            = 1,
    WMEDIARendererReason_Underflow       = 2, /* a track ran out of samples before its end */
    WMEDIARendererReason_TimeAction      = 3, /* a NotifyAndStall time was reached */
    WMEDIARendererReason_AutoplayPolicy  = 4, /* the host may not start audio without a user gesture */
    WMEDIARendererReason_Interrupted     = 5, /* device taken, app in background */
    WMEDIARendererReason_Recovering      = 6, /* session or device lost; the host is rebuilding */
    WMEDIARendererReason_ScheduledStart  = 7  /* waiting for the host time given to SetRate */
} WMEDIARendererReason;

typedef struct WMEDIAClockSnapshot {
    int64_t  mediaTime;                       /* µs: what is seen and heard at hostTime (latency already applied) */
    uint64_t hostTime;                        /* ns */
    double   rate;                            /* effective: 0 while not Playing */
    double   requestedRate;
    WMEDIARendererState state;
    WMEDIARendererReason reason;
    uint32_t timelineEpoch;                   /* bumped by Seek */
    uint32_t reserved;
} WMEDIAClockSnapshot;                        /* now = mediaTime + (GetTime() - hostTime) / 1000 * rate */

typedef enum WMEDIATimeAction {
    WMEDIATimeAction_Notify = 1,              /* queue RendererTimeReached when the timeline reaches mediaTime */
    WMEDIATimeAction_NotifyAndStall = 2       /* and hold the timeline there until SetRate or Seek */
} WMEDIATimeAction;

typedef struct WMEDIARendererAudioOptions { float volume; WMEDIABool muted; WMEDIABool preservePitch; uint32_t reserved; } WMEDIARendererAudioOptions;

typedef enum WMEDIAVideoTargetMode {
    WMEDIAVideoTargetMode_None   = 1,         /* decode nothing for video (audio only, hidden element) */
    WMEDIAVideoTargetMode_Frames = 2,
    WMEDIAVideoTargetMode_Layer  = 3
} WMEDIAVideoTargetMode;

typedef uint32_t WMEDIAVideoTargetFlags;
static const WMEDIAVideoTargetFlags WMEDIAVideoTargetFlags_KeepReadback = 0x01; /* Layer mode: AcquireFrame must keep working
                                                                                   (needs LayerReadback; may cost the system path) */

typedef struct WMEDIAVideoTargetDescriptor {
    const WMEDIAChainedStruct* nextInChain;
    WMEDIAVideoTargetMode mode;
    WMEDIAVideoLayer layer;                   /* mode == Layer */
    WMEDIAVideoTargetFlags flags;
    uint32_t maxHeldFrames;                   /* frames the guest may hold from AcquireFrame; 0 = default (3) */
} WMEDIAVideoTargetDescriptor;

typedef uint32_t WMEDIAAcquireFlags;
static const WMEDIAAcquireFlags WMEDIAAcquireFlags_Repeat    = 0x01;   /* the same frame as lastSerial; *frame is 0 */
static const WMEDIAAcquireFlags WMEDIAAcquireFlags_FirstFrame = 0x02;
static const WMEDIAAcquireFlags WMEDIAAcquireFlags_Late      = 0x04;   /* its interval ended before deadlineMin */

typedef struct WMEDIAAcquiredFrame {
    int64_t  mediaTime;                       /* the frame's timestamp */
    uint64_t displayHostTime;                 /* when the timeline makes it current */
    uint32_t serial;                          /* changes when the frame changes; never 0 */
    WMEDIAAcquireFlags flags;
    uint32_t displayWidth, displayHeight;
} WMEDIAAcquiredFrame;

typedef struct WMEDIARendererStats {          /* getVideoPlaybackQuality and friends */
    uint64_t decodedVideoFrames;
    uint64_t presentedVideoFrames;            /* shown by the layer, or returned by AcquireFrame */
    uint64_t droppedVideoFrames;              /* decoded, never presented */
    uint64_t corruptedVideoFrames;
    uint64_t audioUnderrunFrames;
    uint32_t audioUnderrunCount;
    uint32_t recoveries;                      /* sessions or devices rebuilt by the host */
} WMEDIARendererStats;

WMEDIAStatus wmediaInstanceCreateRenderer(WMEDIAInstance instance, const WMEDIARendererDescriptor* descriptor, WMEDIARenderer* renderer);
void         wmediaRendererDestroy(WMEDIARenderer renderer);
WMEDIAStatus wmediaRendererAddTrack(WMEDIARenderer renderer, const WMEDIATrackDescriptor* descriptor, WMEDIATrack* track);
WMEDIAStatus wmediaRendererSetRate(WMEDIARenderer renderer, double rate, int64_t mediaTime, uint64_t hostTime);
WMEDIAStatus wmediaRendererSeek(WMEDIARenderer renderer, int64_t mediaTime, uint64_t tag);
WMEDIAStatus wmediaRendererGetClock(WMEDIARenderer renderer, WMEDIAClockSnapshot* clock);
WMEDIAStatus wmediaRendererNotifyAtTime(WMEDIARenderer renderer, int64_t mediaTime, WMEDIATimeAction action, uint64_t tag);
WMEDIAStatus wmediaRendererCancelNotify(WMEDIARenderer renderer, uint64_t tag);
WMEDIAStatus wmediaRendererSetAudioOptions(WMEDIARenderer renderer, const WMEDIARendererAudioOptions* options);
WMEDIAStatus wmediaRendererSetVideoTarget(WMEDIARenderer renderer, const WMEDIAVideoTargetDescriptor* target, uint64_t tag);
WMEDIAStatus wmediaRendererAcquireFrame(WMEDIARenderer renderer, uint64_t deadlineMin, uint64_t deadlineMax,
                 uint32_t lastSerial, WMEDIAVideoFrame* frame, WMEDIAAcquiredFrame* info);
WMEDIAStatus wmediaRendererGetStats(WMEDIARenderer renderer, WMEDIARendererStats* stats);

WMEDIAStatus wmediaTrackConfigure(WMEDIATrack track, const WMEDIATrackDescriptor* descriptor);
WMEDIAStatus wmediaTrackEnqueue(WMEDIATrack track, const WMEDIAEncodedChunk* chunk);
WMEDIAStatus wmediaTrackEndOfStream(WMEDIATrack track);
WMEDIAStatus wmediaTrackFlush(WMEDIATrack track);
WMEDIAStatus wmediaTrackGetState(WMEDIATrack track, WMEDIATrackState* state);
void         wmediaTrackDestroy(WMEDIATrack track);

typedef enum WMEDIALayerFit {                 /* CSS object-fit */
    WMEDIALayerFit_Fill = 1, WMEDIALayerFit_Contain = 2, WMEDIALayerFit_Cover = 3
} WMEDIALayerFit;

typedef enum WMEDIALayerCommit {
    WMEDIALayerCommit_Immediate = 1,
    WMEDIALayerCommit_WithNextPresent = 2     /* applied when the window's WebGPU surface next presents (LayerDeferredCommit) */
} WMEDIALayerCommit;

typedef struct WMEDIAVideoLayerDescriptor {
    const WMEDIAChainedStruct* nextInChain;   /* reserved: WMEDIASType_GpuAffinity */
    WMEDIAStringView label;
    WMEDIAStringView windowSelector;          /* what wguiWindowGetSurfaceSelector returned */
} WMEDIAVideoLayerDescriptor;

typedef struct WMEDIALayerGeometry {
    int32_t  x, y;                            /* destination rectangle, window physical pixels, top-left origin */
    uint32_t width, height;
    int32_t  clipX, clipY;                    /* visible part, window pixels; all four 0 = no clip */
    uint32_t clipWidth, clipHeight;
    WMEDIALayerFit fit;
    int32_t  zIndex;                          /* order among this window's layers; < 0 is below the guest surface */
    WMEDIABool visible;
    WMEDIALayerCommit commit;
    uint32_t backgroundColor;                 /* 0xAARRGGBB behind letterboxing; INIT opaque black */
    uint32_t reserved;
} WMEDIALayerGeometry;

typedef uint32_t WMEDIALayerStateFlags;
static const WMEDIALayerStateFlags WMEDIALayerStateFlags_Attached         = 0x01;
static const WMEDIALayerStateFlags WMEDIALayerStateFlags_SystemComposited = 0x02; /* a system video layer or element, not a host blit */
static const WMEDIALayerStateFlags WMEDIALayerStateFlags_HasFrame         = 0x04;
static const WMEDIALayerStateFlags WMEDIALayerStateFlags_WindowLost       = 0x08;
static const WMEDIALayerStateFlags WMEDIALayerStateFlags_OutputRestricted = 0x10; /* reserved: HDCP */

typedef struct WMEDIAVideoLayerState {
    WMEDIALayerStateFlags flags;
    uint32_t queuedFrames;                    /* PresentFrame only */
    uint32_t videoWidth, videoHeight;         /* display size of the content shown */
} WMEDIAVideoLayerState;

WMEDIAStatus wmediaInstanceCreateVideoLayer(WMEDIAInstance instance, const WMEDIAVideoLayerDescriptor* descriptor, WMEDIAVideoLayer* layer);
WMEDIAStatus wmediaVideoLayerSetGeometry(WMEDIAVideoLayer layer, const WMEDIALayerGeometry* geometry);
WMEDIAStatus wmediaVideoLayerPresentFrame(WMEDIAVideoLayer layer, WMEDIAVideoFrame frame, uint64_t hostTime);
WMEDIAStatus wmediaVideoLayerGetState(WMEDIAVideoLayer layer, WMEDIAVideoLayerState* state);
void         wmediaVideoLayerDestroy(WMEDIAVideoLayer layer);
```

| Function | Blocks | Specific statuses and behaviour |
|---|---|---|
| `wmediaInstanceCreateRenderer` | no | `Unsupported` (no `Renderer` feature), `Denied`, `LimitExceeded`. Created `Paused` at media time 0, video target `None` |
| `wmediaRendererAddTrack` | no | `LimitExceeded`: more than `maxTracksPerKind` of a kind. Outcome of the configuration: one `CodecConfigured` record whose object is the track |
| `wmediaRendererSetRate` | no | The synchronizer primitive `setRate:time:atHostTime:` (APL §5.1). `rate == 0` pauses. `mediaTime == WMEDIA_TIME_NONE` keeps the current time. `hostTime != NOW` needs `RendererStartAtTime`. `rate` outside 0 and [0.0625, 16] is `InvalidArgument`; a rate other than 0 or 1 with pitch preserved needs `RendererPitch`, else `Unsupported`. The effective state arrives as `RendererStateChanged` |
| `wmediaRendererSeek` | no | Flushes every track (epochs + 1), bumps `timelineEpoch`, sets the timeline to `mediaTime`, state `Seeking`. The guest then enqueues from the sync sample at or before the target; chunks before the target are decoded and not shown by the host (the `DecodeOnly` flag is not needed). Completes as `RequestCompleted(tag, kind = RendererSeek)` when a video frame for the target is ready (or at once without video), then returns to `Paused` or resumes the requested rate. A newer seek completes the older one `Cancelled` |
| `wmediaRendererGetClock` | no | Cheap; the same triple is in every `RendererStateChanged` record, so a guest needs it only to correct drift |
| `wmediaRendererNotifyAtTime` | no | `NotifyAndStall` is WebKit's `notifyTimeReachedAndStall` (`WK/platform/graphics/AudioVideoRenderer.h`, class `TracksRendererManager`): the guest sets it at the end of its buffered range. At most 8 pending per renderer, else `LimitExceeded`. Each completes with exactly one `RendererTimeReached`, `Cancelled` after a seek |
| `wmediaRendererSetVideoTarget` | no | `Busy`: the layer is another renderer's target or has frames queued by `PresentFrame`. `Unsupported`: the mode is not offered. May need the pipeline rebuilt: the host then queues `TrackNeedsReenqueue` before `RequestCompleted(tag, kind = RendererSetVideoTarget)` |
| `wmediaRendererAcquireFrame` | no | For the display interval [`deadlineMin`, `deadlineMax`] (host ns; both 0 = now) the host returns the frame its cadence picker chooses, as Chromium's `Render(deadline_min, deadline_max)` does (OUT §6.2). `NotFound`: no frame yet. `Success` with `Repeat` and `*frame == 0`: same frame as `lastSerial`. Otherwise a new handle the guest closes. `WouldBlock`: the guest holds `maxHeldFrames`. `InvalidState`: target is `None`, or `Layer` without `KeepReadback`. `Opaque`: protected. Callable from any guest thread |
| `wmediaRendererGetStats` | no | Counters since creation |
| `wmediaTrackConfigure` | no | Mid-stream reconfiguration (quality switch): applies to chunks enqueued after it; the next chunk must be a key chunk; earlier chunks play out. Same kind only |
| `wmediaTrackEnqueue` | no | `WouldBlock`: above the high-water mark; `TrackWritable` follows. `KeyRequired`: after AddTrack, Configure, Flush, Seek or `TrackNeedsReenqueue`. `LimitExceeded` (chunk size). Chunks in decode order |
| `wmediaTrackEndOfStream` | no | No more chunks until a flush or seek; the renderer does not stall at this track's end |
| `wmediaTrackFlush` | no | Discards everything queued for the track; epoch + 1; key chunk next. The timeline is not changed |
| `wmediaTrackDestroy` | no | Removes the track from its renderer |
| `wmediaInstanceCreateVideoLayer` | no | `Unsupported` (no `VideoLayers`), `NotFound` (the selector names no window of this guest that can host a layer), `Denied`, `LimitExceeded`. Created invisible |
| `wmediaVideoLayerSetGeometry` | no | `Unsupported`: `zIndex >= 0` without `LayerOverlay`; `WithNextPresent` without `LayerDeferredCommit`. Only translate, scale and a rectangular clip exist (section 11.2) |
| `wmediaVideoLayerPresentFrame` | no | Tier 1 on a layer: show `frame` at `hostTime` (`NOW` = next refresh). The host takes its own reference. At most 3 queued, else `WouldBlock`. `Busy`: the layer is a renderer's target. `Unsupported` without `LayerPresentFrame` |
| `wmediaVideoLayerDestroy` | no | Detaches; a renderer targeting it falls to `None` and says so with `RendererStateChanged` |

### 3.9 Count

Global 4, instance 9, video decoder 7, audio decoder 7, video encoder 10, audio encoder 9,
video frame 7, audio data 5, audio output 11 (tier 1: 69); renderer 12, track 6, video layer
5 (tier 2: 23). **Total 92.** Tier 2 adds a quarter to the function count and no new value
type on its data path.

---

## 4. Event records

### 4.1 Wire rules and header

gui's rules, unchanged: little-endian, 8-byte aligned, fixed-width fields, no implicit
padding (explicit `reserved`), size a multiple of 8, at most `WMEDIA_MAX_EVENT_SIZE`; a
record the guest does not know, or one longer than it expects, is stepped over by `size`
(`GUI/include/wasmer/gui.h:1957-1981`; SIB §2). Records never contain pixels, PCM or encoded
bytes: they contain handles and sizes.

```c
typedef uint32_t WMEDIAEventFlags;
static const WMEDIAEventFlags WMEDIAEventFlags_Synthetic = 0x01;  /* made by the host to keep the guest's view consistent */
static const WMEDIAEventFlags WMEDIAEventFlags_Coalesced = 0x02;  /* stands for several records the host merged */

typedef struct WMEDIAEventHeader {     /* 32 bytes; gui's header with `window` -> `object`, `device` -> `epoch` */
    uint32_t size;                     /* whole record, a multiple of 8 */
    uint32_t type;                     /* WMEDIAEventType */
    WMEDIAEventFlags flags;
    uint32_t object;                   /* the handle the record is about, or 0 */
    uint64_t timestamp;                /* ns on the clock of wmediaInstanceGetTime; never decreases */
    uint32_t epoch;                    /* the object's epoch when the work behind this record was submitted (4.6) */
    uint32_t sequence;                 /* counts the records this instance has been given */
} WMEDIAEventHeader;
```

### 4.2 Record types

```c
typedef enum WMEDIAEventType {
    WMEDIAEventType_EventsLost               = 0x01,
    WMEDIAEventType_RequestCompleted         = 0x02,
    WMEDIAEventType_SupportAnswer            = 0x03,
    WMEDIAEventType_SupportChanged           = 0x04,
    WMEDIAEventType_CodecConfigured          = 0x10,
    WMEDIAEventType_CodecDequeue             = 0x11,
    WMEDIAEventType_CodecStalled             = 0x12,
    WMEDIAEventType_CodecError               = 0x13,
    WMEDIAEventType_VideoFrameOutput         = 0x14,
    WMEDIAEventType_AudioDataOutput          = 0x15,
    WMEDIAEventType_EncodedChunkOutput       = 0x16,
    WMEDIAEventType_AudioOutputWritable      = 0x20,
    WMEDIAEventType_AudioOutputStateChanged  = 0x21,
    WMEDIAEventType_AudioOutputDeviceChanged = 0x22,
    WMEDIAEventType_AudioOutputUnderrun      = 0x23,
    WMEDIAEventType_RendererStateChanged     = 0x30,
    WMEDIAEventType_RendererTimeReached      = 0x31,
    WMEDIAEventType_RendererFrameAvailable   = 0x32,
    WMEDIAEventType_TrackWritable            = 0x33,
    WMEDIAEventType_TrackNeedsReenqueue      = 0x34,
    WMEDIAEventType_RendererError            = 0x35,
    WMEDIAEventType_VideoLayerStateChanged   = 0x36
} WMEDIAEventType;

typedef enum WMEDIARequestKind {
    WMEDIARequestKind_QuerySupport           = 1,
    WMEDIARequestKind_DecoderDrain           = 2,
    WMEDIARequestKind_EncoderDrain           = 3,
    WMEDIARequestKind_RendererSeek           = 4,
    WMEDIARequestKind_RendererSetVideoTarget = 5
} WMEDIARequestKind;

typedef enum WMEDIAErrorClass {
    WMEDIAErrorClass_Unsupported = 1,  /* this configuration cannot be handled here */
    WMEDIAErrorClass_Data        = 2,  /* the bitstream */
    WMEDIAErrorClass_Lost        = 3,  /* session, device or codec taken away (sleep/wake, GPU change, reclaimed, background) */
    WMEDIAErrorClass_Resource    = 4,  /* no free instance, hardware busy, memory, a limit */
    WMEDIAErrorClass_Internal    = 5,
    WMEDIAErrorClass_Protected   = 6   /* reserved */
} WMEDIAErrorClass;

typedef enum WMEDIAErrorAction {       /* what the object's state is now */
    WMEDIAErrorAction_Dropped          = 1,  /* one chunk produced no output; work continues */
    WMEDIAErrorAction_KeyFrameRequired = 2,  /* still configured; chunks are refused with KeyRequired until a key chunk */
    WMEDIAErrorAction_Unconfigured     = 3,  /* configure again, or destroy */
    WMEDIAErrorAction_Closed           = 4   /* only Destroy is valid */
} WMEDIAErrorAction;

typedef uint32_t WMEDIACodecConfiguredFlags;
static const WMEDIACodecConfiguredFlags WMEDIACodecConfiguredFlags_NonDestructiveDrain = 0x01;
static const WMEDIACodecConfiguredFlags WMEDIACodecConfiguredFlags_Fallback            = 0x02; /* replaces a failed implementation of another class */
static const WMEDIACodecConfiguredFlags WMEDIACodecConfiguredFlags_ZeroCopyImport      = 0x04;
static const WMEDIACodecConfiguredFlags WMEDIACodecConfiguredFlags_Readable            = 0x08;
```

Every record starts with `WMEDIAEventHeader header;`. Sizes include the header.

| Record (object in the header) | Fields after the header, in order | Size | Kind |
|---|---|---|---|
| `EventsLost` (0) | `u32 count; u32 reserved; u64 classes` | 48 | never queued in v0 (4.7) |
| `RequestCompleted` (instance, codec, renderer) | `u64 tag; u32 kind; u32 status; u64 value` | 56 | completion |
| `SupportAnswer` (0) | `u64 tag; u32 index; u32 supportClass; u32 flags; u32 maxInstances; u32 maxWidth; u32 maxHeight` | 64 | completion |
| `SupportChanged` (0) | none | 32 | state |
| `CodecConfigured` (decoder, encoder or track) | `u32 status; u32 supportClass; u32 maxHeldOutputs; u32 reorderFrames; u32 flags; u32 reserved` | 56 | completion |
| `CodecDequeue` (decoder, encoder) | `u32 queuedChunks; u32 queuedBytes` | 40 | mailbox |
| `CodecStalled` (decoder, encoder) | `u32 heldOutputs; u32 maxHeldOutputs` | 40 | mailbox |
| `CodecError` (decoder, encoder) | `u32 errorClass; u32 action; u32 status; i32 platformCode; u64 userData; u32 droppedChunks; u32 reserved` | 64 | error |
| `VideoFrameOutput` (video decoder) | `u32 frame; u32 format; i64 timestamp; u64 duration; u64 userData; u32 codedWidth; u32 codedHeight; u32 visibleX; u32 visibleY; u32 visibleWidth; u32 visibleHeight; u32 displayWidth; u32 displayHeight; u8 primaries; u8 transfer; u8 matrix; u8 range; u32 rotation; u32 frameFlags; u32 heldOutputs` | 112 | output |
| `AudioDataOutput` (audio decoder) | `u32 audioData; u32 format; i64 timestamp; u64 duration; u64 userData; u64 channelMask; u32 frameCount; u32 sampleRate; u32 channelCount; u32 heldOutputs` | 88 | output |
| `EncodedChunkOutput` (encoder) | `i64 timestamp; i64 decodeTimestamp; u64 duration; u64 userData; u32 byteLength; u32 chunkFlags; u32 temporalLayer; u32 heldOutputs` | 80 | output |
| `AudioOutputWritable` (output) | `u32 framesFree; u32 ringFrames` | 40 | mailbox |
| `AudioOutputStateChanged` (output) | `u32 state; u32 reason` | 40 | state |
| `AudioOutputDeviceChanged` (output) | `u32 sampleRate; u32 channelCount; u64 outputLatency; u32 deviceGeneration; u32 flags` | 56 | state |
| `AudioOutputUnderrun` (output) | `u64 underrunFrames; u32 underrunCount; u32 reserved` | 48 | mailbox |
| `RendererStateChanged` (renderer) | `u32 state; u32 reason; i64 mediaTime; u64 hostTime; f64 rate; f64 requestedRate; u32 timelineEpoch; u32 reserved` | 80 | state |
| `RendererTimeReached` (renderer) | `u64 tag; i64 mediaTime; u64 hostTime; u32 action; u32 status` | 64 | completion |
| `RendererFrameAvailable` (renderer) | `i64 mediaTime; u64 displayHostTime; u32 serial; u32 flags; u32 displayWidth; u32 displayHeight` | 64 | mailbox |
| `TrackWritable` (track) | `u32 renderer; u32 queuedChunks; u64 queuedDuration; u32 queuedBytes; u32 reserved` | 56 | mailbox |
| `TrackNeedsReenqueue` (track) | `u32 renderer; u32 reason; i64 mediaTime` | 48 | state |
| `RendererError` (renderer) | `u32 track; u32 errorClass; u32 action; u32 status; i32 platformCode; u32 reserved` | 56 | error |
| `VideoLayerStateChanged` (layer) | `u32 flags; u32 reason; u32 videoWidth; u32 videoHeight` | 48 | state |

Field notes:

- `RequestCompleted.status` is `Success`, `Cancelled` (the object was reset, flushed,
  destroyed, or a newer request replaced this one), or a failure. `value`: for a drain, the
  number of output records it produced; for a seek, the media time of the first frame
  shown; else 0.
- `CodecConfigured.status`: `Success`, `Unsupported`, `LimitExceeded` (no free instance),
  `Denied`. On failure the object is `Unconfigured`. `maxHeldOutputs` is the granted frame
  budget (PRI §15c). `reorderFrames` is how many later frames the host may hold before it
  outputs one (WC §8.3 item 8).
- `VideoFrameOutput` repeats what `wmediaVideoFrameGetInfo` returns so that the common path
  costs no extra call; `frameFlags` are `WMEDIAVideoFrameFlags` plus
  `WMEDIAVideoFrameFlags_Flipped = 0x80`. `heldOutputs` counts this frame.
- `AudioOutputStateChanged.reason` and `VideoLayerStateChanged.reason` use
  `WMEDIARendererReason`.
- `RendererStateChanged` carries exactly a `WMEDIAClockSnapshot`.
- `TrackNeedsReenqueue.mediaTime` is the time from which the host needs samples again; the
  guest enqueues from the sync sample at or before it. `reason`: `Recovering` (session
  lost and the retained samples were not enough) or `None` (the video target changed and
  the pipeline was rebuilt).

### 4.3 Reserved record types

`0x40 KeyMessage`, `0x41 KeyStatusesChanged`, `0x42 RendererWaitingForKey`,
`0x50 AudioDevicesChanged`, `0x51 CaptureStateChanged`, `0x60 MemoryPressure`,
`0x61 LifecycleChanged`, `0x62 RemotePlaybackChanged`, `0x63 PictureInPictureChanged`. A v0
guest steps over them by size.

### 4.4 Back-pressure

Three kinds of record, three rules.

1. **Outputs carry a handle or a slot and are bounded by a budget, never merged, never
   dropped.** Per video decoder at most `maxHeldOutputs` frames exist that were delivered
   (queued or polled) and not closed; per audio decoder the same for audio data; per encoder
   the same for chunks not taken. At the limit the host stops delivering from that object
   and queues one `CodecStalled`.
2. **Input is bounded and says "not now".** `Decode`, `Encode` and `TrackEnqueue` answer
   `WouldBlock` when the object's input queue is full (count or bytes). The promise, which
   replaces FFmpeg's "never `EAGAIN` on both sides" (PRI §15a): *after `WouldBlock`, a
   `CodecDequeue` (or `TrackWritable`) record arrives without any further call, unless the
   object is stalled on held outputs, in which case `CodecStalled` is already queued and
   the dequeue record follows the next close or take.*
3. **Flow and state records are mailboxes.** `CodecDequeue`, `CodecStalled`,
   `AudioOutputWritable`, `AudioOutputUnderrun`, `RendererFrameAvailable`, `TrackWritable`
   and every record marked "state" above have one slot per (object, type). A newer one
   replaces an unread one and sets `Coalesced` (SIB §3a; SIB Implications 5). `CodecError`
   records with action `Dropped` merge the same way and add up `droppedChunks`.

Completions (`RequestCompleted`, `SupportAnswer`, `CodecConfigured`,
`RendererTimeReached`) are one per accepted guest call and are never lost; the call itself
is refused with `LimitExceeded` when the instance could not hold its completion.

### 4.5 Ordering

- Records of one object are in causal order. `CodecConfigured` for a configuration precedes
  every output of chunks submitted after it. Outputs of one decoder are in presentation
  order within an epoch. Every output of a drain precedes its `RequestCompleted`.
  `EncodedChunkOutput` records are in the order `TakeChunk` returns them.
- A `CodecError` with action `Closed` is the last record of its object, after the
  `Cancelled` completions of its pending requests.
- `TrackNeedsReenqueue` precedes the `RequestCompleted` of the `SetVideoTarget` that caused
  it.
- Across objects only `timestamp` (non-decreasing) and `sequence` order records. Nothing
  else is promised.
- Mailbox records are placed in the queue at the position of their latest update [I].

### 4.6 Generations and epochs

Two different counters, both visible:

- The **handle generation** (12 bits inside the handle) protects against use after destroy:
  a stale handle is `InvalidHandle`, never another object (SIB §2).
- The **epoch** of a codec starts at 1 and is incremented by `Reset`. A track's epoch is
  incremented by `TrackFlush` and by `RendererSeek`; a renderer's is its `timelineEpoch`.
  `header.epoch` is the epoch at submission of the work a record reports (PRI §15a; WC §8.3
  item 2). `Configure` does not change the epoch: frames of the previous configuration are
  still wanted (NAU §5.5).

Stale outputs: when the guest polls, the host does not deliver output records whose epoch
is older than their object's current epoch; it closes their handles instead. Such records
never reach the guest. A record the guest had already copied out keeps a valid handle and
its old epoch; the guest compares with the epoch it knows and closes the handle. This
removes MediaCodec's "stale outputs identified by convention" (PRI §14 mistake 6) and does
not depend on the fate of WebCodecs PR #969 (WC Open question 12).

### 4.7 Overflow

The instance queue holds `max_pending_events` records (default 1024, gui's default,
SIB §3a). By 4.4 every record class is bounded at admission: outputs by budgets,
completions by refusing the call, the rest by one slot each. The host therefore never drops
a record, and `EventsLost` exists only so that a later lossy class has a channel. The
embedder limit that fails first is `LimitExceeded` on a create or a request, which is the
house way for a limit to reach a guest (SIB §5).

---

## 5. Semantics the guest can rely on

### 5.1 Reordering

- Output is in presentation order; the host reorders (WC §1.7). VideoToolbox and the
  stateless Linux APIs emit decode order (APL §2.3; LNX §8 item 3), so the reorder buffer
  is host code on those backends: depth from the stream's parameter sets
  (`max_num_reorder_frames` or the level's DPB bound), as Firefox computes it (APL §2.3).
- A host may implement the order by sorting on `timestamp` within that depth. Chunk
  timestamps must therefore be consistent with presentation order. They are otherwise
  opaque: they and `userData` are copied to the output.
- `maxReorderFrames` in the config lets a guest that knows better lower the depth.
  `OptimizeForLatency` asks for the smallest depth the stream proves safe; it never trades
  order for latency.
- `CodecConfigured.reorderFrames` and `WMEDIACodecState.pendingOutputs` tell the guest how
  many frames are inside. WebCodecs has neither (WC §7.3).

### 5.2 Drain and reset

| | `Drain(tag)` | `Reset()` |
|---|---|---|
| Queued input | decoded | discarded |
| Pending outputs | all delivered, then `RequestCompleted` | discarded; unread output records are withdrawn (4.6) |
| Epoch | unchanged | + 1 |
| Configuration | kept | **kept** |
| Next chunk | key chunk, unless `CodecConfigured.flags` has `NonDestructiveDrain` | key chunk |
| Takes effect | in call order | at once |

`Reset` keeps the configuration. WebCodecs returns to `unconfigured` (WC §1.2); here that
would make every seek re-open the decoder, which is the cost Nauta pays today
(`src/embedder/BibMediaSource.cpp:229-237`; NAU §5.7). The browser host calls `reset()`
and re-issues the last `configure()` itself [I]. The destructive drain is the portable
contract because some hardware decoders cannot do better (WC §1.6).

### 5.3 Reconfigure mid-stream

`Configure` on a configured decoder (or `TrackConfigure`) is an ordered control message:

1. Chunks accepted before it are decoded with the old configuration and their frames are
   output; nothing is dropped and the epoch does not change.
2. The next chunk must be a key chunk (`KeyRequired` otherwise).
3. One `CodecConfigured` reports the new implementation; it may differ in class and budget.
4. Frames describe themselves (size, format, colour), so no "format changed" protocol
   exists (PRI §13 item 7; WIN Implications 5).

Hosts do what they must underneath: `VTDecompressionSessionCanAcceptFormatDescription` or
drain-and-recreate (APL §2.1), a queued `configure()` in WebCodecs (NAU §5.5), a new MFT
media type. A codec change (H.264 to VP9) is allowed on the same decoder.

### 5.4 Decode-only pre-roll

A chunk with `WMEDIAChunkFlags_DecodeOnly` is decoded and produces no output record and
uses no frame budget. VideoToolbox has `kVTDecodeFrame_DoNotOutputFrame` (APL §2.2).
WebCodecs has no such flag (NAU §1.4): the JS host closes those frames at output, matching
by timestamp with a per-timestamp FIFO, so chunks of one epoch that share a timestamp are
matched in submission order [I]. In tier 2 the guest does not need the flag: the host knows
the seek target (section 3.8).

### 5.5 Session loss and reclamation

Sessions die while the stream is fine: `kVTInvalidSessionErr` after sleep/wake or a GPU
change (APL §2.6), a browser reclaiming an inactive or background codec with
`QuotaExceededError` (WC §1.9), Android taking a codec (LNX §3.3).

- Tier 1: the host builds a new session itself and queues
  `CodecError { class = Lost, action = KeyFrameRequired }`. The decoder stays configured;
  delivered frames stay valid. If rebuilding fails: `action = Closed`.
- With `TransparentRecovery` the host keeps the compressed chunks since the last key chunk
  (bounded by `max_queued_chunk_bytes`), replays them without output, and the guest sees
  nothing but `recoveries` (APL Implications 12, first option).
- Tier 2: recovery is always the host's job because the host holds the queue. The renderer
  goes `Stalled (Recovering)`, replays, resumes. Only if its retained samples do not reach
  back to a key chunk does it queue `TrackNeedsReenqueue`, WebKit's
  `notifyTrackNeedsReenqueuing` (`WK/platform/graphics/AudioVideoRenderer.h`, class
  `TracksRendererManager`).
- A frame handle outlives the device or session that produced it; if its backing is gone,
  `CopyTo` and imports answer `Lost` (NAU §5.6).

### 5.6 Hardware to software fallback

"Nothing is imitated" (`GUI/README.md:95-97`). The support class is always visible.

- `NoPreference` / `PreferHardware`: if hardware fails at configure or mid-stream and the
  policy allows host software for this codec, the host switches at the next key chunk and
  queues a second `CodecConfigured` with the new class and `Fallback`. Without host
  software: `CodecError { Resource or Lost, Unconfigured or Closed }`.
- `RequireHardware`: never falls back; the guest decides (it may own a faster software
  decoder than the host's, LNX §4.3).
- `PreferSoftware`: host software if any, else hardware, reported.

### 5.7 Error classes

| Class | Typical source | Default action |
|---|---|---|
| `Unsupported` | config probe failed; `NotSupportedError`; no decoder for this profile | `Unconfigured` |
| `Data` | `kVTVideoDecoderBadDataErr`, `EncodingError`, a parser rejecting a header | `KeyFrameRequired`; `Dropped` for an isolated bad or reference-missing frame where the host has `DroppedChunkErrors` (WebKit and Nauta treat those as drops, APL §2.6) |
| `Lost` | 5.5 | `KeyFrameRequired`, else `Closed` |
| `Resource` | "hardware decode resources ... busy" (APL §2.4), instance limits (LNX §3.1), memory, embedder limits | `Unconfigured` |
| `Internal` | host bug, unexpected platform error (`platformCode` has it) | `Closed` |

WebCodecs closes the codec on every decode error (WC §1.2). The browser host hides that: it
creates a new `VideoDecoder` with the last config and reports `Data / KeyFrameRequired`, so
the portable minimum is "resume at a key frame", never "make a new object" [I].

### 5.8 Frame budget and stall

- A decoder's budget is `maxHeldOutputs`, reported in `CodecConfigured`, never below
  `WMEDIAInstanceInfo.minHeldFrames` (4: shown, next, one in flight to the GPU, one spare
  [I]). The host picks it from its pool: VideoToolbox pools grow, so the cap is policy;
  Media Foundation, VA-API and WebCodecs have fixed pools (OUT §2.3, §2.4; WC §3.4), and a
  host that must can copy a frame out of the pool to keep its promise (WIN Implications 7).
- What counts: a backing counts once, however many clones, from delivery until its last
  handle is closed **and** every WebGPU texture imported from it is gone and the GPU has
  finished with it (section 6.3). A guest cannot hide frames from the budget inside
  wasmer-webgpu.
- At the limit: no more output records from that decoder; one `CodecStalled`; decoding
  continues until the host's ready queue (reorder depth + 2 [I]) is full; then `Decode`
  answers `WouldBlock`. Closing one frame resumes everything. WebCodecs stalls silently
  here (WC §3.4); MediaCodec's stall is device-dependent (PRI §14 mistake 5).
- A second, global bound is the embedder's `max_frame_bytes` across all live backings of a
  scope; beyond it frame creation and delivery wait as above.

### 5.9 Threads

Every function may be called from any guest thread. Calls on one codec, track or output are
applied in the order the host receives them; two guest threads racing on one object get an
unspecified order, not corruption. Frames and audio data are usable on any thread, which is
what a compositor thread needs (NAU §5.3; PRI Implications 18). An instance's queue may be
polled from several threads; each record goes to one of them.

### 5.10 Tier-2 guarantees

- **One timeline.** Audio and video of a renderer are presented against one timeline.
  With an audio track it is driven by the audio device; without, by the host monotonic
  clock (APL §5.1; PRI §13 item 10). `mediaTime` in every snapshot is what is seen and
  heard at `hostTime`: output latency is already applied.
- **The timeline never runs past data.** If a track that has not ended runs out of
  samples, the timeline holds (`Stalled, Underflow`) and resumes by itself when samples
  arrive. Video does not run on while audio starves, and audio is not left as the only
  clock that stopped (PRI §14 mistake 21).
- **Presentation does not need the guest.** In Layer mode a frame is shown at its time
  whatever the guest is doing. In Frames mode the frame for any display interval is ready
  for whichever guest thread asks.
- **Honest counters.** `droppedVideoFrames` counts decoded frames never presented: in
  Layer mode those the host skipped, in Frames mode those whose interval passed without an
  `AcquireFrame` that covered it.
- **Tolerance.** A/V offset within ±40 ms when the device reports its latency
  (`LatencyEstimated` clear); this is the acceptance bound of M3 and M4, not a platform
  guarantee [I].

### 5.11 Kill

Per-command `MediaScope`. Closing it stops audio at once, destroys codec sessions, closes
frames and detaches layers without the guest's help; waits return; later imports trap;
`terminate_all()` is sticky (SIB §5; SIB Implications 16). Hardware sessions are scarce, so
teardown never waits for the guest.

---

## 6. Frame to WebGPU

### 6.1 The contract

- wasmer-media **mints a token**: `wmediaVideoFrameGetExternalImage(frame, &image)`, a
  `uint64_t` naming the frame's backing in a registry of the guest's process.
- wasmer-webgpu **consumes it**: the functions are in `webgpu_wasix.h`, next to
  `WGPUWasixSurfaceSourceCanvas`. Neither header includes the other. This is the surface
  selector precedent (`GUI/include/wasmer/gui.h:2467-2476`,
  `WGPU/include/webgpu/webgpu_wasix.h:20-37`) and the web's method placement (OUT §3.3).
- The token is a number, not an unguessable string: it is minted for every shown frame, and
  the registry is per guest process, so there is nothing to guess across a trust boundary
  (unlike a window selector, which names an embedder object; `GUI/src/system.rs:347-363`).
  The host still checks that the token belongs to the calling process.
- Handle tables stay separate (gui 20/12 bits per scope, webgpu 24/8 per process memory,
  SIB §2). The registry is keyed by process memory, the unit the WebGPU host already uses
  (`WGPU/src/native/mod.rs:84-131` per SIB §2), so frames are visible to exactly the unit
  that owns the device (SIB Open question 5).

### 6.2 Declarations (`webgpu_wasix.h`, wasmer-webgpu ABI 0.2)

```c
/* (B) Copy with colour conversion into a texture the guest owns. In v0 on both hosts. */
typedef struct WGPUWasixCopyExternalImageSourceInfo {
    uint64_t image;                    /* from wmediaVideoFrameGetExternalImage */
    uint32_t originX, originY;         /* in display-oriented pixels: after crop to the visible rectangle, rotation, flip */
    WGPUBool flipY;
} WGPUWasixCopyExternalImageSourceInfo;

typedef struct WGPUWasixCopyExternalImageDestInfo {
    WGPUTexture texture;               /* needs CopyDst | RenderAttachment, 2D, single-sampled */
    uint32_t mipLevel;
    WGPUOrigin3D origin;
    WGPUPredefinedColorSpace colorSpace;   /* SRGB or DisplayP3 */
    WGPUBool premultipliedAlpha;
} WGPUWasixCopyExternalImageDestInfo;

WGPU_EXPORT WGPUStatus wgpuWasixQueueCopyExternalImageToTexture(WGPUQueue queue,
    const WGPUWasixCopyExternalImageSourceInfo* source,
    const WGPUWasixCopyExternalImageDestInfo* destination,
    const WGPUExtent3D* copySize) WGPU_FUNCTION_ATTRIBUTE;

/* (A') Import as plane textures. Native hosts, behind a device feature. */
#define WGPUFeatureName_WasixExternalImagePlanes   ((WGPUFeatureName)0x00070001)
#define WGPUFeatureName_WasixExternalTexture       ((WGPUFeatureName)0x00070002)  /* reserved */
#define WGPUFeatureName_WasixExternalImagePlanes16 ((WGPUFeatureName)0x00070003)  /* P010-class planes */

typedef struct WGPUWasixExternalImagePlanes {
    uint32_t planeCount;               /* 1 (RGBA), 2 (Y + UV) or 3 (Y, U, V) */
    WGPUTexture planes[3];             /* the guest releases each; usage TextureBinding */
    WGPUTextureFormat formats[3];      /* R8Unorm, RG8Unorm, R16Unorm, RG16Unorm, RGBA8Unorm, BGRA8Unorm */
    WGPUTextureAspect aspects[3];      /* aspect to create each view with; All on the wgpu host */
    uint32_t widths[3], heights[3];
    uint32_t visibleX, visibleY, visibleWidth, visibleHeight;   /* in plane 0 pixels */
    uint32_t rotation;                 /* degrees clockwise; the guest applies it */
    WGPUBool flip;
    uint32_t bitDepth;                 /* 8, or 10/12 in the high bits of 16 */
    float yuvToRgb[12];                /* as WMEDIAVideoFrameInfo.yuvToRgb */
    uint8_t primaries, transfer, matrix, range;   /* H.273 */
} WGPUWasixExternalImagePlanes;

WGPU_EXPORT WGPUStatus wgpuWasixDeviceImportExternalImagePlanes(WGPUDevice device,
    uint64_t image, WGPUWasixExternalImagePlanes* planes) WGPU_FUNCTION_ATTRIBUTE;
```

Failures follow wasmer-webgpu's rules (`WGPU/docs/architecture.md:194-200`): an unknown or
foreign token, a destination of the wrong usage, or a frame that is `Opaque` is a
validation error on the device and `WGPUStatus_Error`; a wild pointer traps. The copy is
"always available" in the sense that, where the import exists, it works for every
`Importable` frame; whether it was a GPU blit or a host-side upload is reported by
`WMEDIASupportFlags_ZeroCopyImport`, not by failing (WIN Implications 10).

### 6.3 Lifetime until GPU completion

1. A token is valid from `GetExternalImage` until the frame's last handle is closed.
2. **Copy**: the source is captured during the call, as on the web ("captured at the moment
   ... is issued", WC §5.2). The guest may close the frame as soon as the call returns. The
   host keeps the backing until the blit's own submission has completed.
3. **Planes**: the WebGPU host takes its own reference to the backing when it imports. The
   textures stay valid until the guest releases them, even if the frame handle is closed
   first. The WebGPU host drops its reference after the textures are released **and** the
   last submission that used them has completed (`on_submitted_work_done` on wgpu,
   `EndAccess` fence on Dawn, OUT §2.2). Only then does the surface return to the decoder's
   pool. Apple's warning is the reason: a released pixel buffer's IOSurface is recycled
   while Metal may still read it (APL §6.1).
4. Until that moment the backing counts against the decoder's budget (5.8).

This is deliberately not the web's rule. On the web an external texture "expires ... when,
and only when, the source VideoFrame is closed" (WC §5.1) and OUT §3.3 proposes copying
that. In a C ABI it would turn a close on one thread into a use-after-expire on another;
holding a reference in the consumer is what Chromium's sync-token release and Dawn's
`EndAccess` already do (PRI §15c). **This is the one place where I depart from a research
recommendation on purpose.**

### 6.4 What must change in wasmer-webgpu

ABI:

1. `spec/abi.json`: two imports, three feature names, version 0.2. Because of the strict
   import policy a guest that imports them does not instantiate on a 0.1 host
   (`WGPU/docs/architecture.md:303-307`); Nauta ships guest and host together, so that is
   acceptable for the first consumer [I].
2. No change to `webgpu.h`. External texture bindings stay refused in v0
   (`WGPU/src/host/bind.rs:88-89,171-174`); lifting that is roadmap step 2.

Rust (public API, both native backends):

```rust
// wasmer-webgpu: mirror of SurfaceProvider (WGPU/src/surface.rs:13-17)
pub trait ExternalImageProvider: Send + Sync + 'static {
    /// `process` identifies the guest process whose device asks.
    fn open(&self, process: ProcessKey, token: u64) -> Option<ExternalImage>;
}
pub struct ExternalImage {
    pub info: ExternalImageInfo,          // sizes, visible rect, format, colour, matrix
    pub backing: ExternalImageBacking,
    pub keep_alive: Arc<dyn Send + Sync>, // dropped by the WebGPU host at GPU completion
}
pub enum ExternalImageBacking {
    IoSurface { surface: IoSurfaceRef },                          // macOS, iOS
    D3D11Shared { handle: SharedHandle, adapter_luid: u64, array_slice: u32 },
    D3D12Resource { resource: RawResource },
    DmaBuf { planes: Vec<DmaBufPlane>, drm_format: u32, modifier: u64 },
    Cpu { planes: Vec<CpuPlane> },                                // every host's fallback
}
impl WebGpuCtxBuilder { pub fn external_images(self, p: Arc<dyn ExternalImageProvider>) -> Self; }
```

wasmer-media implements the trait behind its `webgpu` cargo feature and the embedder wires
it: `WebGpuCtx::builder().external_images(media.external_images())`, the same shape as
`surface_provider(windows.surfaces(None))` (`GUI/README.md:148-161`). Dependency direction
media → webgpu, optional, as gui → webgpu (`GUI/Cargo.toml:36-38`).

Per backend:

- **wgpu host, copy**: a small host-owned pipeline per device that samples the planes and
  writes RGB into the guest's texture; for `Cpu` backings a `write_texture` of the planes
  straight from host memory into host-owned plane textures, then the same pass. The bytes
  never pass through guest memory (OUT §2.5).
- **wgpu host, planes**: Metal: `newTextureWithDescriptor:iosurface:plane:` twice, then
  `texture_from_raw` and `create_texture_from_hal`; each step exists, the chain has not
  been run (APL §6.2). DX12: `texture_from_raw` over the opened shared resource; Vulkan:
  blocked on dmabuf import (below).
- **Dawn host**: `SharedTextureMemory*` + multi-planar formats + fences, enabled internally
  on the guest's device; guests still cannot name them (OUT §3.3 item 5).
- **Both**: an autorelease pool around the import on Apple (`WGPU/src/native/mod.rs:28-41`).

JS host (`js/webgpu_host.js`):

- `copyExternalImage(handle, source, options)` already exists as an embedder method and
  already accepts a `VideoFrame` (`WGPU/js/webgpu_host.js:3169-3222`). The new import is
  that method reached from the guest, with the source looked up by token:
  `globalThis.__wasmerMediaTakeExternalImage(token, scope)`, the analogue of
  `__wasmerWebGpuGetCanvas(selector, scope)` (`WGPU/src/web/mod.rs:51-60`).
- The import is flagged `suspending`: if the frame has not arrived in this worker yet, it
  awaits it (section 8.2). wasmer-webgpu already requires JSPI in a browser (SIB §3b), so
  this adds no requirement.
- Planes are not offered in a browser: a browser never exposes a frame's planes
  (OUT §2.1).

### 6.5 Zero-copy roadmap, per host

"Proven" means read in a primary source by the research; nothing was run end to end.

| Host | Step 0 (v0) | Step 1 | Proven | Unproven |
|---|---|---|---|---|
| Browser | `copyExternalImageToTexture`: 0 CPU copies, 1 GPU blit into an RGBA texture | `importExternalTexture` behind `WasixExternalTexture` and `texture_external` bindings | Both calls take a `VideoFrame` in workers; frames transfer between workers without a pixel copy; Chrome 116+, Safari 26; Firefox has only the import form, 144, Windows (WC §5.1-5.4). emdawnwebgpu registers JS external textures under C handles (OUT §2.1) | Whether a transferred frame stays zero-copy on a device in another worker (WC Open question 2); when a frame may be closed after import and submit (OUT Open question 7). Graphite cannot sample `texture_external` (OUT §3.1), so step 1 only helps guests with their own shader |
| macOS, wgpu | Planes import (2 single-plane `MTLTexture`s over the IOSurface): 0 copies. Copy path: 1 GPU blit | External texture (`create_external_texture`, Nv12) | Every link of the chain exists in wgpu 29.0.4 and objc2-metal (APL §6.2) | The chain as a whole; colour correctness (a Firefox IOSurface NV12 bug is open, APL §6.2); 10-bit: wgpu's external texture has no P010, so HDR needs `R16`/`RG16` planes plus a guest shader (APL Open question 5) |
| macOS, Dawn | `SharedTextureMemoryIOSurface` + `R8BG8Biplanar420Unorm`: 0 copies | External texture, P010 | Features enabled on Metal at the pinned Dawn; Dawn's own video test takes this path (OUT §2.2) | Not wired in wasmer-webgpu |
| Windows | D3D11 decode, one GPU copy into a shareable NV12 texture, opened on D3D12: 0 CPU, 1 GPU copy (plus the blit on the copy path) | Share the decoder's own texture when the driver decodes into single textures | wgpu `texture_from_raw` on DX12 with NV12/P010; Dawn `SharedTextureMemoryDXGISharedHandle`; array slices cannot be shared (OUT §2.3; WIN §6.1-6.3) | D3D11-to-D3D12 synchronisation without fence support in wgpu-hal (WIN Open question 5); whether MFT output can be made shareable on all drivers (WIN §11) |
| Linux | VA-API surface read to CPU planes, uploaded by the host: 1 CPU copy, none through guest memory | dmabuf import as `R8` + `GR88` single-plane images | `vaExportSurfaceHandle` with separate layers; wgpu 30 imports single-plane dmabufs, wgpu 29 (pinned) cannot; Dawn has `SharedTextureMemoryDmaBuf` (OUT §2.4; LNX §0 item 3, §8 item 7) | Driver acceptance of single-plane imports with the decoder's modifier (LNX Open question 1); needs the wgpu 30 bump, blocked by the SDK's wasm-bindgen pin (`WGPU/Cargo.toml:49-51`) |
| Any, software frames | Host uploads CPU planes: 1 CPU copy | none | | |

Colour: on the copy path the host converts to the destination colour space with the
frame's own matrix, range and transfer; PQ and HLG are tone-mapped to SDR in v0 because the
window surfaces are sRGB (OUT §2.6). HDR output in v0 exists only through a layer with
`LayerHdr`.

---

## 7. Audio output and the clock

### 7.1 Shape

Push into a host ring, never a pull callback (OUT §5.2; PRI §15b). The functions and
structs are in 3.7. The guest owns the media clock in tier 1; the host supplies three
things on one monotonic clock: the audio position, the display's present time, and frame
timestamps (OUT §0 item 6). In tier 2 the renderer owns the timeline of that renderer and
the guest reads it; that is the stated exception to "the guest owns the clock", and it is
scoped to the object that needs it (OUT §6.4).

### 7.2 Formats and resampling

- Write formats: interleaved `F32` (every backend's native format) and `S16` (converted in
  the host) (OUT §5.2). `WriteData` accepts any `WMEDIASampleFormat`.
- Rate: the guest names a rate; the host resamples to the device when they differ and never
  changes the hardware device's rate, which cpal's CoreAudio backend does and which affects
  other applications (APL §7; APL Implications 16). `preferredSampleRate` lets a guest with
  its own resampler avoid a second one.
- Channels: mono and stereo are required; up to 8 with a SMPTE-order mask where the device
  has them. The host down-mixes when the device has fewer [I].
- Several outputs per guest are mixed by the host (OUT §5.2).
- Ring size: `Playback` defaults to about 500 ms, `Interactive` to two device periods
  (OUT §5.2). The embedder's `max_audio_ring_ms` clamps it.

### 7.3 The position snapshot

`framesPlayed` means **heard**: device position minus output latency, the host's best
estimate; `hostTime` is when that was true. A guest extrapolates:

```
heardFrames(t) = framesPlayed + (t - hostTime) * sampleRate / 1e9        while state == Running
mediaTime(t)   = anchorMedia + (heardFrames(t) - anchorFrames) / sampleRate
```

`anchorFrames` is the value of `framesWritten` when the guest wrote the sample whose media
time is `anchorMedia`. `framesPlayed` counts written frames only: silence inserted on an
underrun does not advance it (Chromium's `AudioClock`, PRI §15b) and is counted in
`underrunFrames`. So `framesPlayed <= framesWritten` always, the mapping to media time
survives underruns, and a guest clamps its extrapolation to `framesWritten`. An underrun
does not end the stream (PRI §14 mistake 16).

| Backend | Source of the pair | Latency |
|---|---|---|
| CoreAudio output unit | `mHostTime` of each render callback plus frames rendered | `kAudioDevicePropertyLatency` + unit latency, as cubeb computes it (APL §7) |
| WASAPI shared, event-driven | `IAudioClock::GetPosition(&position, &qpc)`: "the sample that is currently playing through the speakers" (WIN §7) | already in the position |
| PipeWire / PulseAudio / ALSA through cpal | callback timestamp: `playback` is the predicted instant the data reaches the device (OUT §5.1) | where cpal cannot report it: `LatencyEstimated` (LNX Open question 10) |
| Browser | worklet publishes `(framesConsumed, currentFrame)`; the page publishes `getOutputTimestamp()` and `outputLatency` a few times a second; the host converts between the page's and the worker's time origins (OUT §5.3) | `outputLatency`; `LatencyEstimated` where the browser reports 0 [I] |
| Headless | manual or real clock (LNX §7.4) | configured |

The host's device callback only drains the ring and records `(frames, instant)`; it takes
no lock a guest can hold (OUT §5.4).

### 7.4 Underrun, device change, autoplay

- **Underrun**: silence is played, `underrunFrames` and `underrunCount` grow, one
  `AudioOutputUnderrun` mailbox record marks the first since the last report.
- **Device change**: the default device follows the system and the handle survives. The
  host rebuilds the stream on the new device and queues `AudioOutputDeviceChanged` with the
  new rate, latency and `deviceGeneration`; the next snapshot has `Discontinuity`. Never a
  fatal error (WIN Implications 14; PRI Implications 15). Bluetooth latency of 100-300 ms
  is why the guest re-reads after this record (OUT §6.3).
- **Autoplay**: a browser `AudioContext` created without a user gesture starts suspended
  (OUT §5.1). `Start` then answers `Success` and the state record says `Blocked`
  (`AutoplayPolicy`). `framesPlayed` does not advance. The page half resumes the context on
  the next real input event and the state becomes `Running`. The guest chooses what a
  browser would: hold playback (its `play()` promise rejects), or play video muted on the
  monotonic clock, which browsers always allow (OUT §5.2). The embedder policy
  `audio_output = AllowMutedUntilGesture` gives a native host the same behaviour for
  embedders that want it [I].
- **Interrupted / Suspended**: another client took the device, or the host application went
  to the background (APL Implications 20).

### 7.5 Syncing video in tier 1, and what wasmer-gui must add

At each `WGUIEventType_WindowRedrawRequested` the guest computes the media time at the
moment the frame it is about to draw will be visible, `mediaTime(presentTime)`, and shows
the frame whose interval contains it (OUT §6.3). `presentTime` is missing from wasmer-gui
today: the redraw record has flags only (`GUI/include/wasmer/gui.h:1044-1052`). The
addition, in gui:

- `WGUIFeatureName_PresentTiming = 0x25` [I: next free value after `AppIcon = 0x24`,
  `GUI/include/wasmer/gui.h:294`].
- With it, `WindowRedrawRequested` records are 16 bytes longer:
  `u64 presentTime; u64 refreshInterval` (ns, clock of `wguiInstanceGetTime`). Longer
  records are a legal growth channel (SIB §1). Sources: the `requestAnimationFrame`
  timestamp in a browser, the display link's target timestamp on macOS (Nauta already
  carries a `CADisplayLink` patch, `src/patches/wasmer-gui-native-display-link.patch`),
  presentation-time on Wayland (OUT §6.2; OUT Open question 13).
- Without it the guest assumes "now plus one interval" from `WGUIDisplayInfo.refreshRate`.

Late frames, repeats and the cadence choice are guest policy in tier 1 (PRI §13 item 13).
Without audio, muted or `Blocked`, the media clock is the monotonic clock.

### 7.6 Syncing video in tier 2

Frames mode: at the same redraw event the guest calls
`wmediaRendererAcquireFrame(renderer, presentTime, presentTime + refreshInterval, lastSerial, ...)`
and draws what comes back. The cadence decision, the audio extrapolation and the drop
counting are the host's. Any guest thread may do this, which is how a compositor thread
keeps video smooth while the main thread is busy (NAU §5.3). Layer mode: the guest does
nothing per frame.

### 7.7 Hidden pages

A browser stops `requestAnimationFrame` in hidden tabs and throttles page timers unless
the page made sound in the last 30 s (OUT §5.1). Audio keeps rendering. In tier 2 the host
keeps feeding audio by itself. In tier 1 the guest must feed audio from a thread that does
not depend on redraws, woken by `AudioOutputWritable`. Whether worker timers and
`Atomics.wait` timeouts are throttled in hidden pages was not established (OUT Open
question 11); the generic renderer therefore paces its pump on ring consumption, not on
timers (section 8.4) [I].

---

## 8. Browser host architecture

### 8.1 Who owns what

The siblings offer two models: a pure-JS host in the guest's worker whose results need the
worker's event loop, hence JSPI (wasmer-webgpu), and a Rust host inside the SDK's wasm
module whose queue lives in shared memory and wakes a parked guest with `Atomics.notify`
(wasmer-gui) (SIB §3a, §3b, §7). Media takes the second for control and events and puts
every browser media object on threads whose event loops are free (SIB Implications 11, 12;
PRI Implications 4).

| Object | Owner | Why |
|---|---|---|
| Handle tables, limits, event queue, command rings, cadence picker, generic synchronizer logic | Rust core in the SDK module, one memory shared by page and workers (`GUI/docs/architecture.md:241-247`) | Reachable from every thread without a message |
| `VideoDecoder`, `AudioDecoder`, `VideoEncoder`, `AudioEncoder`, every `VideoFrame` and `AudioData`, the fMP4 muxer, `MediaSource` where workers have it | **Media worker**: one dedicated Worker per `MediaCtx`, created by the SDK on first use, never runs guest code | WebCodecs delivers outputs as tasks of the owning global (WC §1.3); this loop is never blocked. WebCodecs and (Chrome 108, Safari 18) MSE are worker-exposed (WC §1.1; MSE §1.8) |
| `AudioContext`, one `AudioWorkletNode` per output or renderer, `<video>` elements, layer DOM, gesture listeners, `getOutputTimestamp()` sampling, `MediaSource` on Firefox | **Page half** (`js/media_page.js`), on the thread that owns the DOM, like `gui_page.js` (`GUI/js/gui_page.js:1-14`) | `AudioContext` is `[Exposed=Window]` (OUT §5.1); elements are main-thread only; Firefox has no MSE in workers (MSE §3.1). This thread may not wait (`GUI/docs/architecture.md:267-272`) |
| Ring reader | **AudioWorklet** thread | `process()` copies 128 frames per call from the shared ring, never blocks (OUT §5.1) |
| `GPUDevice`, textures | Unchanged: the guest's worker (wasmer-webgpu), or the embedder's shared GPU owner worker (Nauta, `tools/wasix/browser-page/shared-gpu-owner.js:138-146`) | "GPU objects belong to the worker that created them" (`WGPU/docs/architecture.md:272-273`) |
| Guest | Its worker(s); may be blocked in `Atomics.wait` at any time | SIB Implications 12 |

An embedder whose GPU owner worker has a free event loop may co-locate the media worker
with it (`MediaCtx` option), so frames never cross workers; the default keeps them apart so
decode callbacks are not tied to render load. Which is faster is gate S3 (PRI Open question
1).

### 8.2 Threads and data paths

```
 page thread                  media worker                 guest worker(s)              GPU owner            worklet
 media_page.js                media_worker.js + core       guest wasm + core imports    webgpu_host.js       ring reader
 ─────────────                ───────────────────          ──────────────────────       ─────────────        ───────────
                              ◄── command ring (SAB) ───── Decode/Enqueue: memcpy chunk
                                  Atomics.waitAsync        into ring, notify, return
                              VideoDecoder.decode()
                              output(frame) ─┐
                              records ───────┼─ event queue (SAB) + Atomics.notify ──► PollEvents / wakes
                                             │                                         a parked WaitEvents
                              frame stays ◄──┘                                         (media's or gui's)
                              here; on GetExternalImage:
                              postMessage(frame clone) ────────────────────────────────► token → VideoFrame
                                                           wgpuWasixQueueCopy… ─────────► copyExternalImageToTexture
                              AudioData.copyTo ─► PCM ring (SAB) ◄── AudioOutputWrite    
                                                      └──────────────────────────────────────────────────────► process()
 getOutputTimestamp ─► position words (SAB) ◄───────────── AudioOutputGetPosition (reads words)
 <video>, layer DOM ◄── postMessage (empty; state is in SAB): geometry, play, rate
 MediaSource handle ◄── transfer (once)   SourceBuffer.appendBuffer(moof+mdat)
```

- **Guest to host**: an import copies its arguments into a per-instance command ring in SDK
  memory and wakes the media worker, which waits with `Atomics.waitAsync`. No message, no
  promise, the import returns at once. Nauta's shared GPU client already works this way
  (`tools/wasix/browser-page/shared-gpu-client.js:1-3`; SIB §7). Chunk bytes are copied
  twice (guest to ring, ring into the `EncodedVideoChunk`); compressed input is cheap to
  copy (SIB Implications 7).
- **Host to guest**: the media worker, the page half or the core writes a record into the
  instance queue and calls `Atomics.notify`. A guest parked in `memory.atomic.wait` wakes;
  "No message is posted, and the guest needs no JSPI to wait"
  (`GUI/docs/architecture.md:243-247`). To wake a guest that sleeps in
  `wguiInstanceWaitEvents`, the embedder plugs `MediaCtx`'s `event_waker` into
  `GuiCtx::event_waker()` (`GUI/src/ctx.rs:279-303`); the gui wait returns
  `WGUIWaitReasons_Woken`. This works for a parked guest because the waker is a shared
  memory write, not a promise in the guest's worker [I: the gui source says the WebGPU case
  needs suspension because WebGPU promises settle in the guest's own worker,
  `GUI/src/ctx.rs:293-295`; media records do not].
- **Frames to the GPU owner**: when the guest asks for a token, the media worker posts a
  clone of the `VideoFrame` to the GPU owner's port (transfer moves a reference, not pixels,
  WC §3.5). If the GPU owner is the guest's own worker, the message is processed when that
  worker's loop next turns; the copy import awaits the arrival, which is why it is flagged
  `suspending` (section 6.4). With a shared GPU owner whose loop is free, nothing suspends.
- **`VideoFrameCopyTo`**: the guest thread parks on a per-call word; the media worker runs
  `frame.copyTo()` into a view on the guest's shared memory while the guest is inside the
  call (a `SharedArrayBuffer` view is an accepted destination, WC §3.3), then notifies.
  The host keeps no pointer past the call.
- **Audio**: `AudioOutputWrite` copies samples from guest memory into the ring during the
  import: one copy, no message (OUT §5.3). The worklet publishes
  `(framesConsumed, currentFrame)` with `Atomics.store`; the page publishes
  `getOutputTimestamp()` and `outputLatency` a few times a second; the core converts time
  origins (OUT §5.3).

### 8.3 Is JSPI required?

Not by wasmer-media. Every `wmedia*` import is synchronous shared-memory work; the two
blocking ones (`WaitEvents`, `VideoFrameCopyTo`) park with `Atomics.wait`, and `WaitEvents`
has the optional suspending form gui has (SIB §3a). JSPI is needed only where wasmer-webgpu
already needs it: `wgpuWasixQueueCopyExternalImageToTexture` in a guest that owns its own
GPU device. Tier-2 Layer mode needs no WebGPU at all. So: codecs, audio, and layer playback
work in a guest that only ever parks; frames into WebGPU inherit WebGPU's requirement
(SIB Open question 2).

### 8.4 Tier 2 in the browser: two backends behind one object

**Generic backend** (WebCodecs + host-side presentation). The media worker runs the same
synchronizer as the native hosts: tracks feed `VideoDecoder`/`AudioDecoder`, decoded audio
goes `AudioData.copyTo` → ring → worklet, the timeline follows the worklet's counters, and
the pump is paced by ring consumption (an `Atomics.waitAsync` on the ring's read index), so
it does not depend on timers that a hidden page may throttle [I].

- Frames mode: the ready queue's metadata (timestamps, serials; at most 8 entries) is in
  shared memory. `AcquireFrame` runs the cadence picker in the guest's own thread over that
  metadata and returns a handle naming a frame in the media worker: no cross-thread round
  trip per redraw [I].
- Layer mode: the media worker draws the chosen frame into an `OffscreenCanvas` whose
  `<canvas>` sits under the guest's canvas, at the worker's own `requestAnimationFrame`
  (workers pace presents with rAF today, `WGPU/js/webgpu_host.js:799-809`). A `VideoFrame`
  is a `CanvasImageSource` (WC §5.3). `SystemComposited` is clear: this is a host blit, but
  it is off the guest's threads.

**Element backend** (a real `<video>` + `MediaSource`). The browser decodes, syncs and
presents (MSE §3 option b), fed with demuxed samples:

- The media worker builds an init segment from the track config (`avcC`, `hvcC`, `av1C`,
  `vpcC`, `esds`, `dOps` boxes from the description bytes) and wraps each batch of enqueued
  chunks in `moof` + `mdat` (hls.js does the same for TS input, MSE §5.2). One
  `SourceBuffer` per track, `mode = "segments"`, real timestamps.
- `MediaSource` lives in the media worker where workers have it and its `handle` is
  transferred to the page once (MSE §1.8); on Firefox it lives in the page half and
  segments are posted with transfer; on iPhone it is a `ManagedMediaSource` with
  `disableRemotePlayback = true` (MSE §1.7).
- The browser's `SourceBuffer` is used as a **pipeline window, not a store**: the host
  appends at most `highWaterDuration` ahead of `currentTime` and removes what is more than
  a second behind. The guest's own MSE stays the only authority for `buffered`, eviction
  and errors. This avoids the "two MSE implementations" cost that MSE §3.2 charges to
  option (b), at the price of the re-mux.
- `SetRate` → `play()` / `pause()` / `playbackRate` / `preservesPitch`. `Seek` → `abort()`,
  `remove()`, set `currentTime`, complete on `seeked`. `NotifyAndStall(T)` → never append
  past T; the element's own `waiting` is the stall. Reconfigure → a new init segment, or
  `changeType()` for another codec.
- Clock: the page half samples `(currentTime, performance.now(), playbackRate)` at every
  `requestVideoFrameCallback` and on `playing`, `pause`, `waiting`, `ratechange`, `seeked`,
  and writes the snapshot to shared memory. Stats: `getVideoPlaybackQuality()`.
- Layer: the `<video>` itself, under the guest canvas (section 11.3). `SystemComposited`
  is set; the browser may promote it to an overlay (MSE §3.2).
- Frames (`KeepReadback` or Frames mode on this backend): `new VideoFrame(video)` in the
  page at the video-frame callback, transferred to the GPU owner (MSE §3.1); one frame per
  acquire, a main-thread hop each, so the support answer omits `Smooth`.
- Autoplay: `play()` with sound rejects with `NotAllowedError` until a gesture (MSE §3.2);
  the renderer reports `Stalled (AutoplayPolicy)`; the page half retries on the next input
  event; a guest may set `muted` and play at once.

Choice, made by the host and visible through `WMEDIASupportUsage`:

| Target | Condition | Backend |
|---|---|---|
| Layer | `MediaSource.isTypeSupported` (or MMS) accepts every track | Element |
| Layer | otherwise, WebCodecs accepts | Generic + canvas presenter |
| Frames | WebCodecs accepts every track | Generic |
| Frames | no WebCodecs for a track, MSE accepts | Element + readback |

Changing the target can change the backend; the host then asks for the samples again with
`TrackNeedsReenqueue`. `WMEDIARendererFlags_PreferSystemPipeline` lets a guest that knows
it will go to a layer start on the element backend.

### 8.5 Browsers lacking pieces

| Missing | Evidence | Tier 1 | Tier 2 |
|---|---|---|---|
| `AudioDecoder`/`AudioData` (Safari 16.4-18.x) | WC §6.1 | Audio decode: `None`. The guest decodes AAC itself and still has `AudioOutput` | Element backend: full audio and video. Layer supported; Frames by readback |
| WebCodecs entirely (Firefox for Android) | WC §6.1 | All codecs `None` | Element backend only [I: that its MSE suffices was not checked] |
| `copyExternalImageToTexture` with a `VideoFrame` (Firefox) | WC §5.4 | The WebGPU host falls back inside the host: `VideoFrame.copyTo` (`format` option: Firefox 130, WC §6.1) then `writeTexture`. One CPU copy, not through guest memory; `ZeroCopyImport` clear | Layer mode unaffected |
| `copyTo({format})` (Safari) | WC §3.3 | `FrameReadbackRGBA` absent; `FrameReadback` in the native format if `format` is not null | unaffected |
| MSE in workers (Firefox) | MSE §1.8 | n/a | `MediaSource` in the page half; one transfer per segment |
| `MediaSource` on iPhone | MSE §1.7 | n/a | `ManagedMediaSource` |
| JSPI | SIB §3b | Codecs and audio work; frames into WebGPU do not (wasmer-webgpu refuses the engine) | Layer works; Frames need WebGPU |
| HEVC without a platform decoder (Chrome), AV1 without hardware (Safari) | WC §6.2 | `None` from the probe; never a host software substitute in a browser | same answer from `isTypeSupported` |
| Cross-origin isolation | SIB §7 | Guests cannot run at all | same |

The capability answers come from `isConfigSupported` and `isTypeSupported` on the host
browser, so they are truthful per browser (SIB Implications 14;
`docs/summaries/analysis-media-playback.md:28-32` made the same point for the first
design).

---

## 9. Native host architecture

### 9.1 Threads

```
 guest threads ── imports ──► MediaScope: handle table, per-object command queues,
                              event queue (lock-free producer side, gui's wait/wake: GUI/src/host/wait.rs)
 codec worker                 one per codec object; applies commands in order; owns the reorder buffer;
                              MTA on Windows (WIN §9); autorelease pool per iteration on Apple
 platform callback threads    VideoToolbox output, MF work queue: hand decoded outputs to the codec
                              worker's output stage and return; never block (APL §2.2)
 audio device thread          CoreAudio IO / WASAPI event / PipeWire: drains the ring, stores
                              (frames, instant); lock-free (OUT §5.4)
 synchronizer thread          one per MediaCtx; timers on the host monotonic clock and on audio positions;
                              drives every generic renderer: pump tracks into decoders, pick frames, present to layers
 window-system thread (gui)   layer attach and geometry, through WindowTarget::run_on_owner_thread and
                              pre_present (WGPU/src/surface.rs:36-51)
 GPU threads (webgpu)         call ExternalImageProvider::open; drop keep_alive at GPU completion
```

No media object ever lives on the window thread (it is an STA on Windows, WIN §9). Waits
sleep in slices and check the scope and the kill flag between them (SIB §3a, §5).

### 9.2 Backends, in order

| OS | Tier 1 video | Tier 1 audio codecs | Audio output | Tier 2 | Layer |
|---|---|---|---|---|---|
| **macOS** (first) | `VTDecompressionSession`, asynchronous, `VTRegisterSupplementalVideoDecoderIfAvailable('vp09')` once at start (APL §2.2, §2.4); `VTCompressionSession` for H.264 and HEVC encode (APL §3) | `AudioConverter` for AAC, Opus, FLAC, MP3 (APL §4) | Own `DefaultOutput` audio unit: follows the default device without a rebuild and does not change the device's rate, which cpal's backend does (APL §7) [I] | `AVSampleBufferRenderSynchronizer` + `AVSampleBufferAudioRenderer` (compressed audio in, its device clock is the master) + our VT decoder; the generic synchronizer is also built, for conformance | `AVSampleBufferDisplayLayer` fed decoded IOSurfaces, as WebKit does on Apple silicon (APL §5.2 items 4, 12); Frames mode is WebKit's "renderless" path (APL §5.2 item 8) |
| **Windows** | Decoder MFTs for H.264 first, then direct DXVA for VP9, AV1, HEVC (WIN Implications 12); D3D11 device on the renderer's adapter LUID (WIN §9); encoder MFTs through `ICodecAPI` (WIN §4) | AAC MFT; Opus from host software | WASAPI shared, event-driven, through cpal, `IAudioClock` for the position (WIN §7) | Generic synchronizer | DirectComposition visual with a decode or YUV swap chain (WIN §6.4), in a tree wasmer-gui owns (section 11.3) |
| **Linux** | VA-API through `cros-codecs`, loaded at run time; then Vulkan Video; V4L2 for ARM (LNX §8 item 11) | host software (royalty-free), system FFmpeg opt-in | cpal: PipeWire, PulseAudio, ALSA (LNX §2.2) | Generic synchronizer | Wayland subsurface below the parent, dmabuf buffers [I]; none on X11 |
| Android, iOS (later) | `AMediaCodec` on a Surface with release-at-time (LNX §3.1); VideoToolbox | platform | AAudio; `AVAudioSession` rules (LNX §3.4) | MediaCodec + Surface is tier 2 Layer natively | Surface |
| **Headless** (default, reference) | `wmedia-test` codec | `wmedia-test` | null sink, manual or real clock | Generic synchronizer | recording sink |

Why macOS has an OS backend for tier 2 and the others start generic: Apple ships the whole
tier-2 object (APL §5.1) and it is the only route there to PiP, AirPlay and FairPlay; on
Windows the equivalent (`IMFMediaEngine`) owns too much for clear content and Chromium
keeps it for protected playback only (WIN §3.5); Linux has none.

### 9.3 Where bitstream parsing happens

| Path | Config records (`avcC`, SPS, `av1C`) | Slice and picture data | Isolation |
|---|---|---|---|
| macOS VideoToolbox | host, Rust, bounds-checked, in process (also yields the reorder depth) | `VTDecoderXPCService`, a sandboxed system service (APL §9) | good; which decoders run in process for an unentitled app is unknown (APL Open question 11) |
| Windows MFT | host converts to Annex B | Microsoft or vendor MFT in the host process (WIN §9) | weak |
| Windows DXVA, Linux VA-API / Vulkan Video | host Rust parsers produce picture parameters; they also validate sizes and DPB against the declared level before any driver sees data (LNX §6.3 G, §8 item 2) | GPU driver | weak to medium |
| Host-native software (rav1d, libopus, Symphonia) | in process | in process, Rust with assembly inner loops | medium (LNX §6.3 D) |
| Wasm codec module, or the guest's own decoder | Wasm | Wasm | the runtime's sandbox |
| Browser host | none of ours | the browser's own processes | the browser's |

### 9.4 Process model

In v0 the host runs in the embedder's process, as the siblings do. Both browsers decode in
a separate sandboxed process (APL §9; LNX §6.2), and this ABI is built not to preclude
that: handles and copies only, no raw pointer to the guest, so a helper process later
changes nothing for guests (LNX §6.3 C; PRI Implications 19). Until then the embedder's
policy is the control (section 10.3).

### 9.5 Headless and test backend

The default cargo features build only this (LNX §7.4, §8 item 18):

- **`wmedia-test` codec**: chunks are a small header (width, height, timestamp, duration,
  key flag, seed, declared reorder depth); the decoded frame is a pattern computed from the
  seed, I420 or NV12; the encoder is the inverse. It exercises configure, reorder, drain,
  reset, reconfigure, decode-only, budgets, stalls and injected errors with no real codec
  and no licence. Frame hashes are the same on every host, so the same manifest programs
  run natively, in Chrome and in CI (SIB §4).
- **Null audio sink** with a manual clock: a test advances time and asserts which frames
  were presented; it can be told to underrun, to change device, to start `Blocked`.
- **Recording layer sink**: every presented frame as (hash, host time, geometry), the
  analogue of `FrameSink` (`WGPU/src/surface.rs:105-200` per SIB §4).
- **Scriptable support table and failure injection**: "hardware H.264 and nothing else",
  session loss at chunk N, reclaim after idle.
- The generic synchronizer runs on these, so tier 2 has deterministic conformance tests
  before any OS backend exists.

---

## 10. Software codecs, licensing and policy

### 10.1 Where software decoders live

| Placement | In v0 | Notes |
|---|---|---|
| OS or hardware decoder, called by the host | yes, per backend | The OS or hardware vendor carries the codec licence (LNX §5.5) |
| Host-native software, royalty-free | behind cargo features, off by default: `sw-av1` (rav1d), `sw-opus` (libopus), `sw-audio` (Symphonia: FLAC, Vorbis, MP3, PCM) | No maintained Rust VP9 decoder exists (LNX §4.1); `sw-vp9` (libvpx) is a C decoder in process and opt-in |
| Host-native software with a licensing burden | never compiled in by default: `sw-ffmpeg` (system FFmpeg, loaded at run time), `sw-openh264` (Cisco's binary, loaded at run time) | H.264, HEVC and AAC still carry pool licences; AAC has no free tier (LNX §5.1, §8 item 14) |
| Wasm codec module loaded by the host | reserved: cargo feature `wasm-codecs`, `MediaCtxBuilder::codec_module(...)` [I] | The option browsers do not have: sandboxed, separately distributed, behind the same ABI (LNX §4.2, §8 item 15). Reported as `HostSoftware`. Not built in v0; AV1 and VP9 speed under Wasm is unmeasured (LNX Open question 6) |
| The guest's own decoder | outside the ABI | Nauta's FFmpeg decodes 1080p H.264 at 135 fps on one thread (`docs/plans/youtube-playback.md:131-141`). Its frames enter the output side with `wmediaInstanceCreateVideoFrame`, then use the same import, layer and encoder paths; they are not pretended to be host frames (PRI Implications 22) |

### 10.2 What the default host ships

`default = []`: the headless backend and nothing else, like wasmer-gui (LNX §7.1). The
`media_wasmer` runner and the Wasmer CLI integration enable the OS backend of their target
and cpal; no software codec. A host then answers:

- H.264, HEVC, AAC: from the OS where it has them (macOS always; Windows by SKU and codec
  pack, WIN Implications 3; Linux by driver), else `None`.
- VP9, AV1: hardware where present; software only if the embedder enabled `sw-av1` /
  `sw-vp9`. On Macs without AV1 hardware the public answer is `None` (APL §2.7).
- Opus, FLAC, Vorbis, MP3: OS where present, `sw-opus` / `sw-audio` where enabled.

A guest that needs a floor keeps its own decoder. The support class tells it when the host
has "nothing better than software" (LNX §4.3).

### 10.3 Embedder policy and limits

```rust
pub struct MediaPolicy {
    pub os_decoders: bool,            // OS and hardware decoders may parse guest bitstreams (default true;
                                      // false for embedders running untrusted guests, LNX §6.4)
    pub native_software: bool,        // host-native software codecs (default true where compiled in)
    pub wasm_codecs: bool,            // host-loaded Wasm codec modules
    pub encoders: bool,               // default true
    pub audio_output: AudioOutputPolicy,   // Deny | AllowMutedUntilGesture | Allow (default Allow natively)
    pub renderer: bool,               // tier 2 (default true)
    pub video_layers: bool,           // default true where a layer provider is wired
    pub frame_readback: bool,         // VideoFrameCopyTo, LayerReadback (default true)
    pub background_playback: bool,    // keep audio when no window is visible (default true)
    pub protected_content: bool,      // reserved, default false
    pub capture: CapturePolicy,       // reserved, default Deny
}

pub struct MediaLimits {
    pub max_instances: u32,           // 16
    pub max_decoders: u32,            // 16 per scope
    pub max_hardware_sessions: u32,   // 4 per scope; a feed page creates many players (MSE §5.3 item 7)
    pub max_encoders: u32,            // 4
    pub max_renderers: u32,           // 16
    pub max_layers: u32,              // 8 per window
    pub max_audio_outputs: u32,       // 16
    pub max_held_frames: u32,         // cap on any decoder's budget: 16
    pub max_frame_bytes: u64,         // decoded backings alive per scope: 512 MiB
    pub max_coded_pixels: u64,        // 8192 x 4320
    pub max_chunk_bytes: u32,         // 8 MiB
    pub max_queued_chunk_bytes: u64,  // per decoder or track: 32 MiB
    pub max_audio_ring_ms: u32,       // 2000
    pub max_pending_events: u32,      // 1024
}
```

Defaults are proposals [I]. Refusals reach the guest as `Denied` or `LimitExceeded` and the
feature disappears from `wmediaHasFeature`; `MediaCtx::usage()` reports live totals
(SIB §5). JS SDK options are plain data validated in Rust:
`media: { permissions: {...}, limits: {...}, mediaWorker: "own" | "gpu-owner" }` (SIB §5).
Today's switches `BIB_MEDIA_HARDWARE=0` and `BIB_MEDIA_CODECS=software`
(`docs/plans/youtube-playback.md:127-130`) become `os_decoders = false`.

---

## 11. DRM/EME and the host-composited video layer

### 11.1 Position on DRM

v0 implements no key system. YouTube, Shorts, TikTok, Twitch, X, Instagram and Vimeo need
none for their ordinary catalogue; Netflix-class services are unusable without one
(MSE §4.5). Clear Key needs nothing from the host: the guest decrypts in Wasm and uses the
ordinary path (MSE §4.4).

What stance B changes is that DRM later is an *addition*, not a new tier:

- The sink it needs already exists and has a second user: a renderer that takes encoded
  samples and presents them itself in a layer (MSE §4.4 items 1, 2).
- Frames are already allowed to be unreadable: `WMEDIAPixelFormat_Opaque`,
  `WMEDIAStatus_Opaque`, `AcquireFrame` answering `Opaque`, layers that refuse readback.
- The enqueue call does not change: encryption metadata is a chained struct on
  `WMEDIAEncodedChunk` (`WMEDIASType_ChunkEncryption`: scheme `cenc` or `cbcs`, key id, IV,
  subsample map, crypt/skip pattern), so retrofitting does not touch every call
  (MSE Implications 9).
- Key-system objects mirror EME one to one and are reserved by name (section 2.2); licence
  traffic stays in the guest, the host moves blobs (MSE §4.4 item 3).
- The browser host needs container bytes, because a CDM is reachable only through
  `HTMLMediaElement` (MSE §3.1). Two routes, to be chosen when DRM is built: re-emit
  `pssh`/`tenc`/`senc` in the element backend's muxer, or the reserved byte-stream track
  (`wmediaTrackAppendBytes`, shaped after WebKit's `RemoteSourceBufferProxy` messages,
  MSE §2.1).

Honest limits (MSE §4.4): Widevine's desktop CDM is licensed to browser vendors, so a
native host cannot simply load it; realistic native DRM is FairPlay on Apple (needs
FairPlay-packaged content and Apple's deployment package, APL Open question 7) and
PlayReady through `IMFMediaEngine` on Windows (WIN §8); Linux has no hardware path. In a
browser host the licence is bound to the hosting page's origin, which a licence server may
reject (MSE Open question 4). None of this is decided by the ABI; the ABI only must not be
in the way.

### 11.2 What the guest loses in Layer mode

The layer is composited by the system or the hosting browser, **below** the guest's
surface (`zIndex < 0`). The guest punches a hole: it clears the video rectangle to
transparent in its own frame. Everything the guest draws over the hole (controls, captions,
menus, rounded-corner masks, a popup) appears over the video, because it is the guest's
surface that is on top. That removes the worst limits of Nauta's first hole-punch design,
which put the element *over* the canvas (`docs/summaries/analysis-media-playback.md:62-67`).

What cannot be had:

| Lost | Why | What the guest does |
|---|---|---|
| Rotation, skew, perspective, any transform beyond translate and scale | The geometry is a destination rectangle (MSE §4.3: hardware pipelines may limit video to rectangular, unrotated regions) | Switch the renderer to Frames |
| Filters and blend modes on the video; `opacity < 1`; masks that mix video with what is behind it | What is behind the video is the window background, not page content | Frames |
| `backdrop-filter` and other effects of overlying content that sample the video | The guest's surface has a hole there, not pixels | Frames |
| Reading pixels: `drawImage(video)`, WebGL/WebGPU textures from the video, `captureStream`, `VideoFrame(video)`, guest-side screenshots | The guest never has the pixels | `KeepReadback` + `AcquireFrame` where `LayerReadback` exists (clear content only: `copyDisplayedPixelBuffer` on Apple, APL §5.1; `new VideoFrame(video)` in a browser, MSE §3.1); else Frames |
| Content between two videos' layers | Layers of one window are ordered only among themselves by `zIndex` | Frames for one of them |
| Frame-exact positioning during scroll and animation | The layer moves in another compositor; without `LayerDeferredCommit` it can trail the page by a frame (OUT §4) | `WithNextPresent` where offered; else accept, or Frames while animating |
| Per-frame control and exact `requestVideoFrameCallback` timing | The host presents | `RendererFrameAvailable` gives media time, display time and size per shown frame, mailbox-merged |
| Colour management by the guest | The system converts and tone-maps | That is the point for HDR (`LayerHdr`) |

A guest switches between Layer and Frames at run time with `wmediaRendererSetVideoTarget`
without tearing playback down; WebKit does the same between its layer and its
decompression session (`renderingCanBeAcceleratedChanged`, `notifyRenderingModeChanged` in
`WK/platform/graphics/AudioVideoRenderer.h`, class `VideoInterface`).

Requirements on the guest in Layer mode: its WebGPU surface must be configured with a
non-opaque alpha mode from the surface's capabilities, and it must render with that
convention (premultiplied in a browser, `PostMultiplied` on wgpu's Metal backend,
`HAL/metal/adapter.rs:423-424`); a fully transparent hole is `(0,0,0,0)` in both.

### 11.3 How wasmer-gui and wasmer-webgpu must change

**The link.** A layer names its window by the window's surface selector, the capability a
guest already holds to draw on that window (`GUI/src/system.rs:347-363`). No gui handle
crosses into media. wasmer-media defines the provider; wasmer-gui implements it behind a
`media` cargo feature, the dependency direction of gui → webgpu:

```rust
// wasmer-media
pub trait VideoLayerProvider: Send + Sync + 'static {
    fn open(&self, selector: &str) -> Option<Arc<dyn VideoLayerHost>>;
}
pub trait VideoLayerHost: Send + Sync + 'static {
    fn attach(&self, layer: PlatformLayer, z_index: i32);        // runs on the window's owner thread
    fn set_geometry(&self, layer: LayerId, g: LayerGeometry, commit: Commit);
    fn detach(&self, layer: LayerId);
    fn size(&self) -> (u32, u32);
}
pub enum PlatformLayer {
    CoreAnimation(CaLayerRef),            // AVSampleBufferDisplayLayer or a CALayer with IOSurface contents
    DirectComposition(DcompVisualRef),    // visual with a decode or YUV swap chain
    WaylandSubsurface(SubsurfaceSpec),    // media supplies dmabuf buffers
    Element(ElementSpec),                 // browser: "video" or "canvas", created by the page half
    Recording(Arc<dyn LayerSink>),        // headless
}
```

**wasmer-gui, guest-visible**: nothing new for layers themselves; one feature,
`WGUIFeatureName_PresentTiming`, with two fields appended to the redraw record (section
7.5). Windows that will host layers need no special flag from the guest [I].

**wasmer-gui, host side**:

| Host | Today | Change |
|---|---|---|
| macOS | winit `NSView`; wgpu's `CAMetalLayer` "is typically a sublayer" of the view's layer (`HAL/metal/surface.rs:133`) | The view's root layer gets an opaque background; video layers are inserted as sublayers below the Metal layer; geometry changes run in a `CATransaction` from `pre_present` so they land with the guest's frame. Open: whether an `AVSampleBufferDisplayLayer` composites correctly under a non-opaque `CAMetalLayer` in a winit view (APL Open question 6): gate S2 |
| Windows | winit HWND; wgpu presents to the HWND, where only `Opaque` alpha exists (`HAL/dx12/adapter.rs:1298`) | gui creates one DirectComposition device, target and root visual per window and owns the tree: video visuals below, one visual for the WebGPU surface above. This answers "which component owns the DirectComposition tree" (WIN Open question 3): the window's owner |
| Wayland | winit surface | a `wl_subsurface` placed below the parent, scaled with a viewport; commits synchronized with the parent's [I]. X11: `VideoLayers` absent |
| Browser | `gui_page.js` creates or adopts the canvas (`GUI/js/gui_page.js:484`) and "is everything that touches the DOM" | Each view gets a positioned wrapper element; layer elements (`<video>` or `<canvas>`) are absolutely positioned inside it, under the guest canvas, with `pointer-events: none`; the guest canvas keeps all input. `media_page.js` asks `gui_page.js` for the wrapper by selector, the way webgpu finds the canvas by the same name (`GUI/js/gui_page.js:353-361`) |
| Headless | `HeadlessSystem` | records attach, geometry and z-order in its transcript |

**wasmer-webgpu**:

| Host | Today | Change |
|---|---|---|
| Browser | Surface configuration already maps `Premultiplied` to `alphaMode: 'premultiplied'` and lists it in the capabilities (`WGPU/js/webgpu_host.js:2598`, `:3030`) | none for layers |
| macOS, wgpu | Metal reports `Opaque` and `PostMultiplied` and sets `setOpaque(false)` for the latter (`HAL/metal/adapter.rs:423-424`, `HAL/metal/surface.rs:82-83`) | Confirm the guest-visible capability list passes the non-opaque mode through for window surfaces (`WGPU/src/host/surface.rs:252-261` builds it from the adapter's list) |
| Windows, wgpu | HWND target | A new `SurfaceTarget` variant that takes the composition visual gui made, so the surface has `PreMultiplied` alpha (`HAL/dx12/adapter.rs:1301-1307`); wgpu-hal can build a surface from a visual (`HAL/dx12/mod.rs:541`). wgpu's own `DxgiFromVisual` mode creates a private tree per HWND (`HAL/dx12/dcomp.rs:60-100`), which a second owner cannot share, so the visual must come from gui [I] |
| Linux, wgpu/Vulkan | | `PreMultiplied` composite alpha where the compositor offers it (`HAL/vulkan/conv.rs:507-512`) |
| All native | `WindowTarget::pre_present` exists (`WGPU/src/surface.rs:47-51`) | gui's implementation applies pending layer geometry there: this is `LayerDeferredCommit` |
| All | `ExternalImageProvider`, the two imports | section 6.4 |

In the browser a deferred commit is exact only when the page thread draws both (the
`HTMLCanvasElement` path, where each guest frame reaches the page as an `ImageBitmap`,
`SDK/js/src/webgpu-canvas.ts:1-15` per SIB §6); with an `OffscreenCanvas` the canvas
commits from the worker and the element's style from the page, so the feature is not
offered there [I].

### 11.4 What a layer is for tier 1

`wmediaVideoLayerPresentFrame(layer, frame, hostTime)` shows a tier-1 frame on a layer at a
time: Android's release-at-time, and the first of the "three ways out" for frames on
Windows (LNX §8 item 6c; WIN Implications 8a). A guest with its own sync logic (an
FFmpeg-style player) gets the overlay path without adopting the renderer. This is the
second reason the layer is its own object and not a renderer option.

---

## 12. Nauta integration

### 12.1 What is deleted, what stays

| Deleted or replaced | By |
|---|---|
| `tools/wasix/browser-page/native-media.rs` (the `/bib-media/h264` file device) and `src/native/media/HardwareVideoDecoder.{h,cpp}` | the native host (NAU "What Nauta would delete") |
| `src/napi/bindings/MediaSourceBindings.cpp:241-549` (the NAPI WebCodecs provider, its timestamp set for decode-only frames, its `copyTo` RGBA chain) | the JS host |
| `src/embedder/BibMediaCodec.cpp:31-55,156-237` (plane pool, `wgpuQueueWriteTexture` uploads, device-keyed re-upload) | frame import (section 6) |
| The nine-function codec seam `src/embedder/BibMediaCodec.h:11-26` | one `WMEDIARenderer` per player |
| **Stance B only:** the player's own clock and pacing in `src/embedder/BibMediaSource.cpp` (`m_time` wall clock `:519-536`, 60/120 Hz timers `:562-571`, the display-clock watchdog `:572-594`, `BibVideoClock` `:247-260`), `presentCodec` and the late-frame policy (`src/native/media/MediaDecoder.cpp:464-473`), the PCM that is decoded and dropped (`BibMediaSource.cpp:419-423`) | the renderer's timeline, cadence and audio path |
| The guest-side reorder queue (`MediaDecoder.cpp:205-213`) and the 32 MiB / level 4.2 caps that exist because decoded frames lived in wasm32 memory (`src/embedder/BibMediaCodec.cpp:94-99`) | host reorder; frames stay in the host |

Stays: `FragmentedMP4`, `ProgressiveMP4`, `BibSourceBuffer` and its six hooks, WebCore's MSE
algorithms, engine registration, and FFmpeg in the guest as an optional fallback for hosts
that answer `None` (NAU "What Nauta would delete"). New guest work that this design does
not remove: a WebM demuxer for VP9 and Opus, `changeType`, streaming progressive playback
(MSE §5.3; NAU §1.5).

### 12.2 WebCore seams and the functions they bind to

WebCore's port-neutral renderer interface exists in the pinned checkout
(`WK/platform/graphics/AudioVideoRenderer.h`, listed in `WK/Headers.cmake:2533`) and has a
factory hook (`WK/platform/MediaStrategy.h:61`), but its only implementation and its only
consumers are Cocoa (`WK/platform/MediaStrategy.cpp:91-95`,
`MediaPlayerPrivateMediaSourceAVFObjC`, `MediaPlayerPrivateWebM`). So Nauta writes
`AudioVideoRendererWasmerMedia` against that interface and has `BibMSEPlayer` consume it;
when upstream moves more ports to it the binding is already in the right place [I]. This
settles NAU Open question 7 as far as reading the tree can.

| WebCore (`AudioVideoRenderer.h` unless noted) | wasmer-media |
|---|---|
| `addTrack(TrackType)`, `removeTrack` | `wmediaRendererAddTrack`, `wmediaTrackDestroy` |
| `enqueueSample(track, sample)` (from `SourceBufferPrivate::enqueueSample`, `WK/platform/graphics/SourceBufferPrivate.h:179-190`) | `wmediaTrackEnqueue`; `MediaSample` flags map to `Key` and `DecodeOnly` (`IsSync`, `IsNonDisplaying`, `WK/platform/MediaSample.h:77-134`) |
| `isReadyForMoreSamples`, `requestMediaDataWhenReady` | the last `WouldBlock`, then the `TrackWritable` record; no host call to ask |
| `allSamplesInTrackEnqueued` (`SourceBufferPrivate`) | `wmediaTrackEndOfStream` |
| `flush()`, `flushTrack(track)` | `wmediaTrackFlush` |
| `notifyTrackNeedsReenqueuing`, `notifyWhenRequiresFlushToResume` | `TrackNeedsReenqueue` record |
| `play(hostTime)`, `pause(hostTime)`, `setRate`, `effectiveRate`, `stall` | `wmediaRendererSetRate`; state from `RendererStateChanged` |
| `prepareToSeek`, `seekTo` | `wmediaRendererSeek`, then re-enqueue from the sync sample |
| `currentTime`, `timeIsProgressing`, `notifyEffectiveRateChanged` | the snapshot in the last `RendererStateChanged`, extrapolated in the guest; `wmediaRendererGetClock` about once a second to correct drift. YouTube reads the time often, so it must cost no host call (NAU §5.2) |
| `notifyTimeReachedAndStall`, `cancelTimeReachedAction`, `performTaskAtTime` | `wmediaRendererNotifyAtTime`, `wmediaRendererCancelNotify` |
| `setVolume`, `setMuted`, `setPreservesPitchAndCorrectionAlgorithm` | `wmediaRendererSetAudioOptions` |
| `setIsVisible`, `setPresentationSize`, `contentBoxRectChanged`, `renderingCanBeAcceleratedChanged` | `wmediaRendererSetVideoTarget`, `wmediaVideoLayerSetGeometry` |
| `notifyFirstFrameAvailable`, `notifyWhenHasAvailableVideoFrame`, `notifySizeChanged` | `RendererFrameAvailable` record (also feeds `requestVideoFrameCallback` metadata) |
| `currentVideoFrame`, `paintCurrentVideoFrameInContext`, `currentNativeImage` | `wmediaRendererAcquireFrame`, then `wgpuWasixDeviceImportExternalImagePlanes` (native: Graphite takes plane textures, `src/graphics/GraphiteBackend.cpp:597-619`) or `wgpuWasixQueueCopyExternalImageToTexture` (browser) |
| `videoPlaybackQualityMetrics` | `wmediaRendererGetStats` |
| `platformVideoLayer` | a hole-punch quad plus a `WMEDIAVideoLayer`; upstream's `MediaPlayerPrivateHolePunch` is the template (`docs/summaries/analysis-media-playback.md:22-27`) |
| `notifyWhenErrorOccurs` | `RendererError` record |
| `setCDMInstance`, `setInitData`, `attemptToDecrypt` | reserved |
| `MediaPlayerFactory::supportsTypeAndCodecs` (`WK/platform/graphics/MediaPlayer.h:114-127`) | `wmediaInstanceGetSupport` from the warmed cache; "players pick what is advertised" (NAU §5.7) |
| `MediaEngineConfigurationFactory` (MediaCapabilities) | `wmediaInstanceQuerySupport`: `Smooth`, `PowerEfficient` |
| WebCodecs web API creators (`WK/platform/VideoDecoder.h:45-85`, `VideoEncoder.h:45-88`, `AudioDecoder.h`, `AudioEncoder.h`) | tier-1 codecs, one to one |
| `AudioDestination` (Web Audio; pull, 128-frame quantum, `WK/platform/audio/AudioDestination.h:49-88`) | `WMEDIAAudioOutput` in `Interactive` mode: a guest audio thread with its own instance renders quanta ahead when `AudioOutputWritable` wakes it; `AudioIOPosition` from `wmediaAudioOutputGetPosition` |
| `decodeAudioData` (`WK/platform/audio/AudioFileReader.h:42`) | `ProgressiveMP4` + `WMEDIAAudioDecoder` + `wmediaAudioDataCopyTo` |
| `MediaRecorderPrivate` | tier-1 encoders; the muxer stays in the guest |
| `audioSourceProvider()` (`MediaElementAudioSourceNode`) | not served by a renderer in v0: its audio never enters the guest. That element falls back to a tier-1 audio decoder feeding the Web Audio graph (section 14, question 13) |
| Fullscreen | wasmer-gui (`wguiWindowSetFullscreen` is already imported, `tools/wasix/page/gui-imports.txt`); the video goes to Layer |

### 12.3 Which target Nauta uses when

1. **Frames by default.** The retained renderer draws the element's current frame each
   time it composites (`src/embedder/BibRetainedRenderer.cpp:477-483`); that call becomes
   `AcquireFrame`. The planned video node in committed scenes
   (`docs/plans/youtube-playback.md:222-225`) shrinks to "hold a renderer handle, call
   `AcquireFrame` on the compositor thread": no decoder queue, no clock, no audio on that
   thread. Until that node exists the main thread still acquires, and a long task still
   drops frames in Frames mode; audio and decode no longer starve.
2. **Layer** for fullscreen first, then for any video whose layer has no transform beyond
   translate and scale, opacity 1, no filter, no mask, and nothing sampling it; WebCore
   already computes whether a video can be rendered "accelerated" and tells the renderer
   (`renderingCanBeAcceleratedChanged`). A page that then draws the video into a canvas
   gets `KeepReadback` or a switch back to Frames.

### 12.4 Copies per decoded frame, before and after

| Host | Today | v0, Frames | v0, Layer |
|---|---|---|---|
| In-tab, Chrome | 3 CPU copies of RGBA plus an upload, one promise chain per frame; about 10% dropped at 480p60 (NAU §1.4) | 0 CPU copies, 1 GPU blit (`copyExternalImageToTexture`) | 0; the browser composites the element |
| macOS, VideoToolbox | 2 CPU copies of NV12 (3.1 MB at 1080p) and a staging-to-texture copy; about 3% of a core (NAU §1.2) | 0 copies (planes import); 1 GPU blit on the copy path | 0; Core Animation composites the IOSurface |
| Native, FFmpeg in the guest | 1 CPU copy (plane upload) (NAU §1.3) | unchanged | 1 CPU copy (`CreateVideoFrame`), then the layer |
| Windows | not supported | 0 CPU, 1 GPU copy (2 on the copy path) | 0 with a decode swap chain, else 1 GPU blit (WIN §6.4) |
| Linux, VA-API | not supported | 1 CPU copy inside the host until dmabuf import | same until dmabuf buffers on the subsurface |

Per encoded sample: 5 copies natively today (NAU §1.2) become 3 (parser, import, CoreMedia
block); in-tab 2 stay 2 (ring, chunk constructor). Decoded audio: today decoded and
dropped; with a renderer it never enters guest memory. Host calls per shown frame: Frames
mode about five (enqueue, acquire, token, import, close), constant; Layer mode one
(enqueue). Host-call transitions are a measured cost here (about 8% of YouTube's boot work,
`docs/plans/youtube-playback.md:278-280`).

---

## 13. Milestones

Baselines from this repository: in-tab about 10% dropped frames at 480p60
(`docs/plans/youtube-playback.md:16-18`); native 1080p60 at 21-22% of a core, Chrome 14.6%
(`:171-184`); 197-248 frames dropped in YouTube's first 12 s, Chrome 8 (`:267-273`).
YouTube stops serving this client after about 60 s for attestation reasons
(`:19-25`), so "YouTube watch page" criteria are measured over the first 55 s and long
runs use a self-hosted MSE page with the same formats (itag 299 H.264 1080p60 + itag 140
AAC). Thresholds are proposals [I].

**M0. Spikes that can kill the stance (standalone programs, no guest, two weeks).**

| Spike | Assumption under test | Pass | If it fails |
|---|---|---|---|
| S1 Browser element pipeline | A `<video>` + `MediaSource` fed with re-muxed samples from a worker, used as a pipeline window, under a transparent WebGPU canvas whose worker runs a synthetic 1 s busy loop every 5 s | Chrome and Safari 26: 1080p60 H.264 + AAC for 5 min with at most 0.5% dropped (`getVideoPlaybackQuality`), first frame under 500 ms after the first append, seek under 300 ms, hole and video never more than one frame apart during a 60 Hz scroll (screen recording) | Layer mode in the browser is the generic canvas presenter only; browser DRM loses its base; the element backend is dropped from v0 |
| S2 macOS layer | An `AVSampleBufferDisplayLayer` on an `AVSampleBufferRenderSynchronizer` composited under wgpu's non-opaque `CAMetalLayer` in a winit view | Correct z-order and punch-through; geometry within one frame of the surface during resize and scroll; whole-process CPU at 1080p60 at most 12% of a core | macOS layer mode waits; tier 2 ships Frames only natively and the power claim is withdrawn |
| S3 Browser frame path | `VideoDecoder` in a media worker, frames transferred to the GPU worker, `copyExternalImageToTexture`, the copy awaited through JSPI | 1080p60 for 5 min with 0 CPU copies and 0 dropped; under 1 ms of GPU-worker time per frame; 4K60 measured | Co-locate decoders with the GPU owner (the `mediaWorker: "gpu-owner"` option becomes the default) |
| S4 wgpu Metal planes | IOSurface → two `MTLTexture`s → `texture_from_raw` → `create_texture_from_hal`, sampled while the decoder's pool recycles | 10 min at 1080p60, sampled output within ±1 per channel of a CPU reference, no stale-surface frames | macOS v0 uses the copy path (1 GPU blit) or the Dawn host |
| S5 Parked wake | A record written by another thread wakes a guest parked in `wguiInstanceWaitEvents` through the embedder waker, without JSPI | Wake latency under 1 ms median in Chrome | Media needs its own wait in the guest's loop, or gui's suspending wait becomes a requirement |

**M1. Spec and headless host.** `spec/media.json` from sections 3 and 4; codegen;
`media.h`, `media_names.h`, `abi_check`, `header_use`, `link_all`; `abi_sweep`; headless
backend with `wmedia-test`, null sink, recording layer; the generic synchronizer; manifest
programs (`decode`, `reorder`, `drain_reset`, `reconfigure`, `budget`, `lost`, `encode`,
`audio_clock`, `renderer_sync`, `renderer_stall`, `layer`, `newer`, `misuse`, `killed`,
`threads`); loom model of the wait path (SIB §4). Exit: every function used by at least
one program (webgpu's coverage gate); transcripts identical on macOS, Linux and Windows CI.

**M2. Browser, tier 1.** WebCodecs decoders, the AudioWorklet output, the copy import in
wasmer-webgpu's JS host; the same manifest in Chrome via Playwright. Exit, Nauta in-tab
Chrome on the YouTube watch page: audio plays; 1080p60 H.264 + AAC with at most 1% dropped
frames after the first 12 s; A/V offset within ±45 ms on a flash-and-beep clip; at most 60
frames dropped in the first 12 s (today 197-248).

**M3. Browser, tier 2.** Generic backend (Frames, canvas layer) and element backend.
Exit: with the guest main thread stalled 1 s every 5 s, 0 audio underruns over 5 min in
both modes; Layer mode drops at most 2 frames per stall; at most 20 frames dropped in the
first 12 s of the watch page (Chrome: 8); Safari 26 passes the same manifest.

**M4. macOS native.** VideoToolbox, AudioConverter, the output unit, planes import, the
AVFoundation renderer, the layer. Exit: 1080p60 at most 16% of a core in Frames mode and
at most 12% in Layer mode (today 21-22%; Chrome 14.6%); after sleep/wake playback resumes
within 1 s with no guest call; the manifest passes on both the AVFoundation and the generic
renderer.

**M5. Encoders on real backends.** VideoToolbox H.264/HEVC, the browser's `VideoEncoder`
and `AudioEncoder`. Exit: decode → encode → decode round trip within a PSNR bound;
realtime 720p30 `L1T2` with `SetRates` changes and forced key frames; a frame decoded by
the host reaches the encoder with no CPU copy on macOS.

**M6. Windows, then Linux.** MFT + WASAPI + copy path; VA-API + cpal + host upload. Their
layers (DirectComposition tree, Wayland subsurface) are each gated by a spike of their own.
Exit: the M2 criteria natively on each.

**M7. Freeze `wasmer_media_v0`.** Not before Nauta and one non-browser consumer run
unchanged: an FFmpeg hwaccel plus an SDL3 audio driver over wasmer-media [I] (SIB
Implications 19).

Order of risk: S1 and S2 decide whether Layer mode is real on the two first hosts; S3 and
S4 decide the cost of Frames; everything after M1 is engineering against a fixed spec.
Tier 1 lands before tier 2 on every host (M2 before M3; within M4), so a slip in tier 2
never blocks codecs and audio.

---

## 14. Risks and open questions

| # | Risk or question | Why it is open | Experiment that closes it |
|---|---|---|---|
| 1 | The element backend may not behave as a sample pipeline: start-up latency, stalls on small gaps, seek cost, `ManagedMediaSource` eviction "for any reason" (MSE §1.7) | Nobody here has driven MSE this way; MSE §3.3 lists re-mux as an option, not a result | S1, plus the same test on iPhone Safari with MMS |
| 2 | Opus-in-MP4 and VP9-in-MP4 may not be accepted by every browser's MSE, which would need a WebM muxer too | Not in the research | `MediaSource.isTypeSupported('audio/mp4; codecs="opus"')` and `'video/mp4; codecs="vp09.00.40.08"'` on Chrome, Safari, Firefox |
| 3 | Layer geometry trails the page in a browser with an `OffscreenCanvas` | Two threads commit (section 11.3) | S1's scroll measurement; if over one frame, Nauta uses Layer only when the video rectangle is static, or the `HTMLCanvasElement` path |
| 4 | `AVSampleBufferDisplayLayer` under a non-opaque `CAMetalLayer` in a winit view | APL Open question 6 | S2 |
| 5 | Two tier-2 implementations on macOS (AVFoundation and generic) diverge in `NotifyAndStall` precision, renderless frame timing, seek completion | Inherent in using the OS object | Run the M1 renderer programs against both in M4; if AVFoundation cannot pass, it is used for Layer only and Frames stays generic |
| 6 | Frames crossing workers: zero-copy after transfer, cost of the awaited copy, when a frame may be closed | WC Open question 2; OUT Open questions 6, 7 | S3, in Chrome and Safari 26 |
| 7 | The wgpu Metal chain and its colour path | APL Open question 4 | S4 |
| 8 | A media record waking a parked gui wait without JSPI | My inference in 8.2 | S5 |
| 9 | Real frame budgets per backend | PRI Open question 7; WC Open question 5 | A program that holds frames until `CodecStalled` on VideoToolbox, MFT, VA-API, Chrome and Safari; the numbers go into each host's `maxHeldOutputs` |
| 10 | Quality of the audio position: cpal on PipeWire, Bluetooth, `outputLatency` in each browser, "heard" versus "handed to the device" | OUT Open question 10; LNX Open question 10; PRI Open question 5 | Flash-and-beep clip with a loopback capture per backend; decide where `LatencyEstimated` is set; if cpal cannot report, use cubeb there |
| 11 | Hidden tabs: are worker timers and `Atomics.waitAsync` throttled | OUT Open question 11 | Generic backend, tab hidden for 10 min, count underruns; if throttled, drive the pump from the worklet's message port |
| 12 | Windows layer: a DirectComposition tree owned by gui, a wgpu surface made from gui's visual, D3D11-to-D3D12 synchronisation | WIN Open questions 3, 5; my reading of `HAL/dx12/dcomp.rs` | A spike before M6: winit window, two visuals, a decode swap chain below a premultiplied wgpu surface |
| 13 | `MediaElementAudioSourceNode` and any consumer that needs the PCM of a renderer | Tier 2 keeps audio in the host | Count use on target sites; if needed, add a feature "renderer audio tap" that delivers `AudioDataOutput` records in parallel (grow-only) |
| 14 | One video and one audio track per renderer | v0 limit | Track switching (`audioTracks`) on real sites; raise `maxTracksPerKind` later |
| 15 | What YouTube and TikTok pick once VP9, AV1 and HEVC are advertised truthfully | MSE Open questions 1, 2; NAU Open question 10 | Trace `isTypeSupported` and `decodingInfo` calls and the chosen itags from the in-tab guest, per support table |
| 16 | The strict import policy of wasmer-webgpu: a guest that imports the two new functions cannot start on a 0.1 host | `WGPU/docs/architecture.md:303-307` | Decide with wasmer-webgpu's maintainers whether the two imports live in a separate, leniently stubbed module (`wasmer_webgpu_ext_v0`) [I] |
| 17 | Decoded-frame transfer when the guest's own worker owns the GPU and is parked for long | The clone waits in that worker's message queue | Measure memory held under a 5 s park; cap by counting posted clones against the budget (already the rule in 5.8) |
| 18 | In Frames mode a guest with one thread still drops frames while it is busy | True by construction; only Layer mode or a compositor thread fixes it (12.3) | M3 measures both modes under the synthetic stall |
| 19 | Licensing: whether calling OS decoders needs a pool licence; whether any AAC software decoder can be on by default; whether a registry of Wasm codec modules makes its operator a distributor | LNX Open question 8 | Legal review before any `sw-*` feature is enabled in a shipped binary |
| 20 | In-process decoding of untrusted bitstreams on Windows and Linux | LNX §6.3 B | Out of scope for v0; the policy switch is the control; a helper-process host is the follow-up the ABI allows |
| 21 | Scope: tier 2 adds one synchronizer, two OS-specific backends and layer work in two siblings; it can starve tier 1 of attention | Stance B's own cost | The milestone order (tier 1 first on every host) and the M0 gates; if S1 and S2 both fail, fall back to tier 1 plus the generic renderer in Frames mode, which needs no sibling change |
| 22 | WebCodecs PR #969 (outputs after `reset()`), HDR through WebGPU, Firefox's JSPI and WebGPU coverage, iOS and Android hosts | Not researched to a conclusion (WC Open questions 8, 12; SIB §4 "Chrome only") | Re-check before M7; none blocks v0 |

Points of the research consensus this design keeps: house style, WebCodecs-shaped codecs,
opaque frames with explicit close, MSE bookkeeping in the guest, push audio with a position
clock, copy-into-a-guest-texture as the universal frame path. Where it differs, it says so:
the renderer owns its own timeline (7.1); imported textures hold their backing instead of
expiring at close (6.3); `Reset` keeps the configuration (5.2); `VideoFrameCopyTo` blocks
instead of completing by record (3.6); decoded audio can go to the output without entering
the guest (`wmediaAudioOutputWriteData`, 3.7).

