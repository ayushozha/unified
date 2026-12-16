# wasmer-media design A: codec-first minimal

Date: 2026-11-11. Panel stance A. Design only: nothing was built or run.

**How to read the citations.** `(siblings §3a)` means the report `siblings.md`,
section 3a, in `docs/research/wasmer-media-2026-11-11/`. The other reports are
cited the same way: `webcodecs`, `output-sync`, `nauta-consumer`, `prior-art`
(`prior-art-apis.md`), `mse-eme` (`mse-eme-sites.md`), `apple`, `windows`,
`linux` (`linux-android-software.md`). Code is cited as `path:line`, with
`GUI/` = the wasmer-gui reference checkout, `WGPU/` = the wasmer-webgpu
reference checkout (both under the session scratchpad `refs/`), and paths
without a prefix in this repository. **[I]** marks my own inference or guess.
Numbers given as targets are mine and are [I] unless a source follows.

---

## 1. Thesis

1. v0 is five things and nothing else: WebCodecs-shaped **decoders**, opaque
   **frame handles**, one **copy-into-a-WebGPU-texture** call, a **push audio
   output with a position clock**, and **capability queries**. 43 imports in
   `wasmer_media_v0`, one import added to `wasmer_webgpu_v0`.
2. The guest keeps everything a player is: demux, MSE buffers, the media clock,
   frame choice, A/V sync policy. The host supplies only facts the guest cannot
   get itself: decoded pictures, an audio position `(frames, host time,
   latency)`, and one monotonic clock shared with wasmer-gui.
3. wasmer-gui's house style is followed to the letter: statuses with
   `Unimplemented = 0`, typed `u32` handles, guest-allocated memory, polled
   self-sized records, one wait, tagged requests, queried features.
4. Encoders, capture, a host renderer/layer tier, a timebase and DRM are
   **reserved by number and by struct slot today** (section 2.2) and arrive as
   new functions, new record types and new chained structs. No v0 struct or
   record is re-laid.
5. The riskiest assumptions (the browser frame hop and the browser audio clock)
   are tested by two one-week spikes before `spec/media.json` is written
   (section 13).

**Is WebCodecs strong enough as the model?** For the codec half, yes, with
nine named additions; for everything else it is silent and v0 fills the gap.

- It maps 1:1 onto handles, structs and statuses (webcodecs §8.1), it is what
  the browser host must speak anyway, and its configure/description/access-unit
  shape is exactly the input of VideoToolbox, Media Foundation transforms and
  the stateless Linux APIs once the host converts framing (apple Implications
  1-2; windows Implications 1-2; linux §8 item 1).
- It is not enough as written. v0 adds what the research found missing:
  (1) a bounded input with `WouldBlock` instead of an unbounded queue
  (webcodecs §1.4; prior-art §14 mistake 3); (2) an epoch on every record so
  stale output after a reset is recognised by value (webcodecs §8.3 item 2;
  prior-art §14 mistake 6); (3) a host-stated limit of open frames and a stall
  signal (webcodecs §3.4, §8.3 item 3); (4) a decode-only flag per chunk
  (nauta-consumer §5.7); (5) a per-chunk cookie (webcodecs §8.3 item 7);
  (6) a reset that keeps the configuration, so a seek is cheap (nauta-consumer
  §5.7; prior-art §14 mistake 8); (7) a non-fatal "interrupted, resume at a key
  chunk" in place of "every error closes the codec" (apple Implication 12;
  webcodecs §8.3 item 10); (8) a support answer that is a class
  (hardware / software / none / unknown), not a boolean (linux §4.3);
  (9) explicit close with no garbage collector behind it (prior-art §15c).
- It has no audio output, no clock, no containers and cannot carry DRM
  (webcodecs §7.1, §7.2). v0 adds the first two, leaves the third in the guest,
  and reserves the fourth for a different object family.

**What role does MSE play?** None in the ABI. MSE's bookkeeping (segment
parsing, track buffers, eviction, `buffered`) is portable engine code in every
browser and already runs in the guest (mse-eme §0, §2.6; nauta-consumer §1.1).
MSE shapes v0 only through what a `SourceBuffer` implementation needs from the
layer below: reconfigure at a key chunk without tearing the decoder down,
decode-only pre-roll, drain and reset as distinct operations, and audio writes
buffered ahead (prior-art Implication 21; nauta-consumer Implication 15).
Byte-stream ingestion is reserved as an optional extension of the reserved
renderer tier, for exactly one case: EME when the host is a browser
(mse-eme §6.2 step 3).

---

## 2. Layering and scope

```
 guest (Wasm)                                         host
 ┌──────────────────────────────────────────────┐
 │ demux (fMP4, WebM, ...)   MSE / SourceBuffer │    nothing: never crosses the ABI
 │ media clock, frame picker, A/V sync policy   │
 ├──────────────────────────────────────────────┤
 │ <wasmer/media.h>  wasmer_media_v0            │──► decoders, frames, audio ring, clock,
 │   decoders · frames · audio data             │    support table, event queue
 │   audio output · support · events            │
 ├──────────────────────────────────────────────┤
 │ <webgpu/webgpu_wasix.h>  wasmer_webgpu_v0    │──► copy external image -> guest texture
 ├──────────────────────────────────────────────┤
 │ <wasmer/gui.h>  wasmer_gui_v0                │──► redraw pacing, the one wait point
 └──────────────────────────────────────────────┘
```

### 2.1 In v0

| Area | What | Why it cannot be left out |
|---|---|---|
| Instance, features, events, wait/wake, time | house skeleton | (siblings Implications 1-4) |
| Support query | synchronous getter over a cache, filled by a tagged request | `supportsTypeAndCodecs` is synchronous, browsers answer by promise (nauta-consumer Implication 3; webcodecs §8.3 item 4) |
| Video decoder, audio decoder | configure / decode / drain / reset / state / destroy | the codec half |
| Video frame | info / clone / close / copy-to / request-pixels | opaque handles; pixels only by explicit copy |
| Audio data | info / copy-to / close | PCM must be readable by the guest (nauta-consumer §2.1 row 12) and does not fit in a record |
| Audio output | info / create / write / position / start / pause / discard / volume / destroy | the largest functional gap today (nauta-consumer §1.5; mse-eme §5.3 item 4) |
| WebGPU copy | `wgpuWasixQueueCopyExternalImageToTexture` | the only shape both hosts can implement today (output-sync §3.2 B) |

### 2.2 Reserved (named now, built later)

Everything below has its number or slot fixed in v0 so that adding it is purely
additive. "Stub" means the import is absent on a v0 host, so the lenient hooks
answer `WMEDIAStatus_Unimplemented` (siblings §1).

| Reserved part | ABI slots held in v0 | How it is added |
|---|---|---|
| Video / audio **encoders** | handle types `WMEDIAVideoEncoder`, `WMEDIAAudioEncoder`; features `0x21`, `0x22`; `WMEDIACodecKind_VideoEncode = 3`, `_AudioEncode = 4` in the support query; event types `0x30-0x3F`; handle type `WMEDIAEncodedChunk` | new functions `wmediaInstanceCreateVideoEncoder`, `wmedia*EncoderConfigure/Encode/Drain/Reset/GetState/Destroy`, `wmediaEncodedChunkGetInfo/CopyTo/Close`; record `ChunkOutput` carries a chunk *handle*, never bytes. Input is the existing `WMEDIAVideoFrame` / `WMEDIAAudioData` handle, unchanged |
| Frames made by the guest | features `VideoFrameFromBuffer = 0x23`, `VideoFrameFromExternalImage = 0x24` | `wmediaInstanceCreateVideoFrame(instance, info, planes)`; the reverse of section 6 (webgpu mints an id from a texture) for render-to-encode (output-sync §7) |
| **Capture** and audio input | features `0x2C-0x2E`; event types `0x40-0x4F`; handle types `WMEDIACaptureSource`, `WMEDIAAudioInput` | sources emit the existing `VideoFrameOutput` / `AudioDataOutput` records; the header's `source` field is already a generic handle (apple §8; windows §10) |
| **Zero-copy** texture forms | webgpu instance features `WasixExternalTexture = 0x00070002`, `WasixExternalImagePlanes = 0x00070003`; names `wgpuWasixDeviceImportExternalTexture`, `wgpuWasixDeviceImportExternalImagePlanes` | new imports in `wasmer_webgpu_v0`; the 16-byte image id of section 6 is their input unchanged |
| GPU pairing of a decoder | sType `WMEDIASType_VideoDecoderConfigTargetDevice = 0x0001` | chained into `WMEDIAVideoDecoderConfig`; v0 hosts skip it (not must-understand) |
| **Timebase / host synchroniser** | handle type `WMEDIATimebase`; feature `0x27`; sType `WMEDIASType_AudioOutputTimebase = 0x0002` | chained into `WMEDIAAudioOutputDescriptor` (output-sync §6.4) |
| **Renderer tier** (host decodes, syncs, presents) and **video layer** | handle types `WMEDIARenderer`, `WMEDIAVideoLayer`; features `0x28`, `0x29`; event types `0x50-0x5F` | new object family fed with the *existing* `WMEDIAChunk` struct (mse-eme §6.2 step 2) |
| **DRM / EME** | `WMEDIAChunkFlags_Protected = 0x8`; sType `WMEDIASType_ChunkEncryption = 0x0003`; frame flag `Protected`; pixel format `Opaque = 0` is already legal; handle types `WMEDIAKeySystem`, `WMEDIAKeySession`; feature `0x2A`; event types `0x60-0x6F` | section 11 |
| MSE byte-stream append | feature `ByteStreamAppend = 0x2B` | a function on the reserved renderer only |
| Device enumeration / selection | feature `AudioOutputDevices = 0x25`; `deviceGeneration` already in the position struct | new list getter and a chained struct on the output descriptor |
| Host time-stretch | feature `AudioOutputTimeStretch = 0x26` | `wmediaAudioOutputSetRate` |
| Non-destructive drain | feature `NonDestructiveDrain = 0x20` | changes only whether a key chunk is required after `Drain` (webcodecs §8.3 item 9) |
| HDR metadata | feature `HdrMetadata = 0x30` | new getter `wmediaVideoFrameGetHdrMetadata` and a longer `VideoFrameOutput` record |
| Event fd | feature `EventFd = 0x2F` | with wasmer-gui's reserved feature of the same name (siblings §8 item 3) |

Growth rules that make this safe, all taken from wasmer-gui (siblings §1):
new functions are stubbed on old hosts; records are self-sized and unknown ones
are stepped over; every in-struct starts with `nextInChain`; **out-structs
never grow** (a new fact gets a new getter or a longer record), which is why no
out-struct in section 3 has a chain or a size field.

### 2.3 Rejected

| Rejected | Why |
|---|---|
| `SourceBuffer` / byte-stream ingestion in the base ABI | duplicates the guest's MSE with host-specific eviction and `buffered` (mse-eme Implication 1); no native mapping except private or legacy APIs (apple §5.1 `AVStreamDataParser` is SPI) |
| A host "player" object as the base | the two examples both grew escape hatches or documented limits (prior-art §14 mistake 20, Implication 16) |
| Callbacks into the guest, including a pull audio callback | forbidden by the siblings' first rule and undeliverable to a blocked worker (siblings §3; prior-art §15b) |
| Stateless decode (guest parses, host gets picture parameters) | makes every guest carry parsers and a DPB (prior-art §14 mistake 1). windows Implication 13 proposes it for sandboxing; I reject it for v0 and keep the host parsers in Rust behind the validation step of section 9 [I] |
| Chunk objects, `retain`/`release` | chunks are values copied during the call (webcodecs Implication 3); `Clone` + `Close` is enough and gui has no reference counts (siblings §2) |
| The word "flush" | it means drain in three shipping APIs and discard in three others (prior-art §12) |
| `ImageDecoder` | a demuxer plus decoder; the first consumer has image decoders (webcodecs Open question 9) |
| Keeping the `/bib-media/h264` file device as a transport | one blocking write per sample, a full plane copy per frame, no GPU surface (nauta-consumer §5.1) |
| A null audio output on hosts without a device | "nothing is imitated" (`GUI/README.md:95-97` via siblings §1). The feature is absent and the guest runs its monotonic-clock path, which it needs anyway for muted and audio-less media |

### 2.4 Where I depart from the converged points

No converged point is wrong. Four need a refinement that the reports did not
state together:

1. **12-bit generations are too few for frame handles.** gui's encoding is
   `(generation << 20) | (index + 1)` (`GUI/src/host/table.rs:55-68`). A frame
   slot reused 60 times a second wraps a 12-bit generation in 68 s, after which
   a use-after-close names a live frame of the same type. Frames and audio data
   therefore use a second table with the split reversed (20-bit generation,
   12-bit index, slots reused oldest-first). Guests never see the difference.
2. **`VideoFrame.copyTo` cannot be synchronous in a browser host** (it returns
   a promise, webcodecs §3.3) and the host may not write guest memory after a
   call returns (siblings §2 "Who allocates"). `CopyTo` therefore uses gui's
   clipboard pattern: it may answer `Pending`, a tagged request fetches the
   pixels into host memory, then `CopyTo` answers
   (`GUI/include/wasmer/gui.h:2378-2396`).
3. **The WebGPU-side function cannot be stubbed.** wasmer-webgpu refuses a
   module at instantiation when it imports a name the host does not know
   (siblings §1 "wasmer-webgpu"). A guest that imports the copy call needs a
   wasmer-webgpu of ABI 0.2 or newer. That is wasmer-webgpu's rule for every
   addition and I keep it; it means "can I import frames" is answered by the
   webgpu version plus an instance feature, not by `Unimplemented`.
4. **"The guest owns the clock" needs a host guarantee to be safe:** the audio
   ring must keep playing through guest stalls. v0 fixes a default ring of
   500 ms and makes the host, not the guest, the consumer (section 7).

---

## 3. Object model and the full v0 function list

### 3.1 Conventions (identical to wasmer-gui unless stated)

- Import module `wasmer_media_v0`; header `<wasmer/media.h>`; macro
  `WMEDIA_IMPORT(name)`; no guest library; prefix `wmedia` / `WMEDIA`.
- `WMEDIA_ABI_VERSION = major << 16 | minor`, starting at `0x00000001` (0.1),
  carried by the instance descriptor's INIT macro. While the major is 0 the
  host refuses any other minor at `wmediaCreateInstance` with `Unsupported`,
  exactly as gui does (`GUI/src/host/global.rs:19-33` via siblings §1). The
  module is **held open** on those terms until the freeze gate of section 13,
  then declared grow-only, as gui was (siblings §8 item 2).
- wasm32 lowering, struct rules, `_Force32` enums, `WMEDIABool = uint32_t`,
  strings as `WMEDIAStringView`, INIT macros: gui's generator rules verbatim
  (siblings §2 "Layout rules").
- Units: host times are `uint64_t` nanoseconds on the clock of
  `wmediaInstanceGetTime`. **Media timestamps are `int64_t` microseconds and
  durations `uint64_t` microseconds**, because the browser host passes them
  through WebCodecs unchanged (webcodecs §8.1). A guest that needs exact
  rational times keys them by the chunk cookie.
- All functions may be called from any guest thread. Calls on one decoder are
  serialised by the host; the order of two concurrent calls on the same decoder
  is unspecified, so a guest feeds a decoder from one thread at a time
  (prior-art Implication 18). Frame and audio-data handles are valid on every
  thread, in every host.
- Scope: one handle table per `MediaScope` (a command and what it spawns), like
  gui's `GuiScope` (siblings §5). An instance and everything made on it dies
  with the wasm instance that created it.
- `"signals": true` on `PollEvents` and `WaitEvents`; only `WaitEvents` is
  `"blocking": true` (siblings §3a).

```c
#define WMEDIA_IMPORT_MODULE "wasmer_media_v0"
#define WMEDIA_ABI_VERSION   (0x00000001U)
#define WMEDIA_MAX_EVENT_SIZE (8192)       /* same as gui, so one poll buffer serves both */
#define WMEDIA_STRLEN        (SIZE_MAX)
#define WMEDIA_WAIT_FOREVER  (UINT64_MAX)
#define WMEDIA_STYPE_MUST_UNDERSTAND (0x80000000U)
#define WMEDIA_NO_TIMESTAMP  (INT64_MIN)

typedef uint32_t WMEDIABool;
typedef uint32_t WMEDIAInstance;       /* 0 is never a handle */
typedef uint32_t WMEDIAVideoDecoder;
typedef uint32_t WMEDIAAudioDecoder;
typedef uint32_t WMEDIAVideoFrame;     /* frame table: 20-bit generation (2.4 item 1) */
typedef uint32_t WMEDIAAudioData;      /* frame table */
typedef uint32_t WMEDIAAudioOutput;

typedef struct WMEDIAStringView { const char* data; size_t length; } WMEDIAStringView;
typedef struct WMEDIAChainedStruct { struct WMEDIAChainedStruct* next; uint32_t sType; } WMEDIAChainedStruct;
```

### 3.2 Enumerations

```c
typedef enum WMEDIAStatus {              /* 0x00-0x0D are gui's values and meanings */
    WMEDIAStatus_Unimplemented   = 0x00, /* host lacks the function; nothing done or written */
    WMEDIAStatus_Success         = 0x01,
    WMEDIAStatus_Error           = 0x02,
    WMEDIAStatus_Unsupported     = 0x03,
    WMEDIAStatus_InvalidArgument = 0x04,
    WMEDIAStatus_InvalidHandle   = 0x05,
    WMEDIAStatus_BufferTooSmall  = 0x06, /* the size needed was written; nothing else was */
    WMEDIAStatus_Pending         = 0x07, /* the answer needs a request first */
    WMEDIAStatus_Denied          = 0x08,
    WMEDIAStatus_LimitExceeded   = 0x09,
    WMEDIAStatus_NotFound        = 0x0A,
    WMEDIAStatus_Busy            = 0x0B,
    WMEDIAStatus_Lost            = 0x0C, /* the object's host side is gone (decoder Failed) */
    WMEDIAStatus_Cancelled       = 0x0D,
    WMEDIAStatus_WouldBlock      = 0x0E, /* bounded input is full; a record will say when to retry */
    WMEDIAStatus_KeyRequired     = 0x0F, /* the next chunk must be a key chunk; this one was not taken */
    WMEDIAStatus_InvalidState    = 0x10, /* e.g. Decode with no configuration accepted */
    WMEDIAStatus_Force32 = 0x7FFFFFFF
} WMEDIAStatus;

typedef enum WMEDIAFeatureName {
    WMEDIAFeatureName_VideoDecoder          = 0x01, /* a video decoder may be creatable: ask GetSupport */
    WMEDIAFeatureName_AudioDecoder          = 0x02,
    WMEDIAFeatureName_AudioOutput           = 0x03,
    WMEDIAFeatureName_SupportSync           = 0x04, /* GetSupport never answers Pending */
    WMEDIAFeatureName_VideoFrameCopyTo      = 0x05, /* readback in the frame's own format */
    WMEDIAFeatureName_VideoFrameCopyToRGBA  = 0x06, /* readback converted to RGBA/BGRA, sRGB */
    WMEDIAFeatureName_VideoFrameCopyToSync  = 0x07, /* CopyTo never answers Pending */
    WMEDIAFeatureName_ExternalImage         = 0x08, /* frames carry an id a paired wasmer-webgpu accepts */
    WMEDIAFeatureName_AudioFormatS16        = 0x09,
    /* 0x20-0x30 reserved, see 2.2 */
    WMEDIAFeatureName_Force32 = 0x7FFFFFFF
} WMEDIAFeatureName;

typedef enum WMEDIACodecKind {
    WMEDIACodecKind_VideoDecode = 1, WMEDIACodecKind_AudioDecode = 2,
    /* 3 VideoEncode, 4 AudioEncode: reserved */
    WMEDIACodecKind_Force32 = 0x7FFFFFFF
} WMEDIACodecKind;

typedef enum WMEDIAHardwarePreference {
    WMEDIAHardwarePreference_NoPreference    = 0,
    WMEDIAHardwarePreference_PreferHardware  = 1,
    WMEDIAHardwarePreference_PreferSoftware  = 2,
    WMEDIAHardwarePreference_RequireHardware = 3, /* lets a guest with its own software codec decline the host's (linux §4.3) */
    WMEDIAHardwarePreference_Force32 = 0x7FFFFFFF
} WMEDIAHardwarePreference;

typedef enum WMEDIASupportClass {
    WMEDIASupportClass_None     = 0,  /* cannot be decoded here, or policy forbids it */
    WMEDIASupportClass_Hardware = 1,  /* OS / GPU decoder */
    WMEDIASupportClass_Software = 2,  /* host-provided software */
    WMEDIASupportClass_Unknown  = 3,  /* supported, the host cannot tell which (a browser) */
    WMEDIASupportClass_Force32 = 0x7FFFFFFF
} WMEDIASupportClass;

typedef uint32_t WMEDIASupportFlags;
static const WMEDIASupportFlags WMEDIASupportFlags_Smooth          = 0x1;
static const WMEDIASupportFlags WMEDIASupportFlags_PowerEfficient  = 0x2;
static const WMEDIASupportFlags WMEDIASupportFlags_ExternalImage   = 0x4; /* frames will be importable */
static const WMEDIASupportFlags WMEDIASupportFlags_CopyTo          = 0x8; /* frames will be readable */

typedef enum WMEDIAPixelFormat {         /* names follow WebCodecs VideoPixelFormat where one exists */
    WMEDIAPixelFormat_Opaque  = 0,       /* no CPU layout; may still be importable */
    WMEDIAPixelFormat_I420    = 1,  WMEDIAPixelFormat_I420A   = 2,
    WMEDIAPixelFormat_I422    = 3,  WMEDIAPixelFormat_I444    = 4,
    WMEDIAPixelFormat_NV12    = 5,
    WMEDIAPixelFormat_I420P10 = 6,  WMEDIAPixelFormat_I422P10 = 7,  WMEDIAPixelFormat_I444P10 = 8,
    WMEDIAPixelFormat_I420P12 = 9,  WMEDIAPixelFormat_I422P12 = 10, WMEDIAPixelFormat_I444P12 = 11,
    WMEDIAPixelFormat_P010    = 12, /* not in WebCodecs; what VideoToolbox and D3D give for 10 bit */
    WMEDIAPixelFormat_NV12A   = 13,
    WMEDIAPixelFormat_RGBA    = 16, WMEDIAPixelFormat_RGBX = 17,
    WMEDIAPixelFormat_BGRA    = 18, WMEDIAPixelFormat_BGRX = 19,
    WMEDIAPixelFormat_Force32 = 0x7FFFFFFF
} WMEDIAPixelFormat;

/* ITU-T H.273 code points, as WebCodecs VideoColorSpace (webcodecs §8.1; apple §2.5). 2 = unspecified. */
typedef struct WMEDIAColorSpace {
    uint8_t primaries;   /* 1 bt709, 5 bt470bg, 6 smpte170m, 9 bt2020, 12 smpte432 (P3) ... */
    uint8_t transfer;    /* 1 bt709, 13 iec61966-2-1 (sRGB), 16 pq, 18 hlg ... */
    uint8_t matrix;      /* 0 rgb, 1 bt709, 5 bt470bg, 6 smpte170m, 9 bt2020-ncl ... */
    uint8_t range;       /* 0 unspecified, 1 limited, 2 full */
} WMEDIAColorSpace;      /* size 4, align 1; INIT = {2, 2, 2, 0} */

typedef enum WMEDIAAudioSampleFormat {
    WMEDIAAudioSampleFormat_F32       = 1,  /* interleaved, -1.0 .. +1.0 */
    WMEDIAAudioSampleFormat_F32Planar = 2,
    WMEDIAAudioSampleFormat_S16       = 3,  /* interleaved; needs AudioFormatS16 */
    WMEDIAAudioSampleFormat_Force32 = 0x7FFFFFFF
} WMEDIAAudioSampleFormat;

typedef enum WMEDIADecoderStateValue {
    WMEDIADecoderStateValue_Unconfigured = 1,
    WMEDIADecoderStateValue_Configured   = 2,
    WMEDIADecoderStateValue_Failed       = 3, /* terminal; every call answers Lost until Destroy */
    WMEDIADecoderStateValue_Force32 = 0x7FFFFFFF
} WMEDIADecoderStateValue;

typedef enum WMEDIAAudioOutputState {
    WMEDIAAudioOutputState_Paused      = 1, /* created so; the ring fills, nothing plays */
    WMEDIAAudioOutputState_Running     = 2,
    WMEDIAAudioOutputState_Blocked     = 3, /* started, but the platform wants a user gesture first */
    WMEDIAAudioOutputState_Interrupted = 4, /* the system took the device (a call, another app) */
    WMEDIAAudioOutputState_NoDevice    = 5, /* the device went away and no default replaced it */
    WMEDIAAudioOutputState_Force32 = 0x7FFFFFFF
} WMEDIAAudioOutputState;

typedef uint32_t WMEDIAWaitReasons;      /* gui's values */
static const WMEDIAWaitReasons WMEDIAWaitReasons_Events      = 0x1;
static const WMEDIAWaitReasons WMEDIAWaitReasons_Woken       = 0x2;
static const WMEDIAWaitReasons WMEDIAWaitReasons_Interrupted = 0x4;

typedef uint32_t WMEDIAChunkFlags;
static const WMEDIAChunkFlags WMEDIAChunkFlags_Key         = 0x1;
static const WMEDIAChunkFlags WMEDIAChunkFlags_DecodeOnly  = 0x2; /* decode, output nothing (seek pre-roll) */
static const WMEDIAChunkFlags WMEDIAChunkFlags_HasDuration = 0x4;
/* 0x8 Protected: reserved */

typedef uint32_t WMEDIAVideoDecoderFlags;
static const WMEDIAVideoDecoderFlags WMEDIAVideoDecoderFlags_OptimizeForLatency = 0x1;
static const WMEDIAVideoDecoderFlags WMEDIAVideoDecoderFlags_Flip               = 0x2;

typedef uint32_t WMEDIAFrameUsage;       /* a hint; 0 = host decides */
static const WMEDIAFrameUsage WMEDIAFrameUsage_ExternalImage = 0x1; /* will go to WebGPU */
static const WMEDIAFrameUsage WMEDIAFrameUsage_CopyTo        = 0x2; /* will be read back */

typedef uint32_t WMEDIAVideoFrameFlags;
static const WMEDIAVideoFrameFlags WMEDIAVideoFrameFlags_HasDuration   = 0x01;
static const WMEDIAVideoFrameFlags WMEDIAVideoFrameFlags_Flip          = 0x02;
static const WMEDIAVideoFrameFlags WMEDIAVideoFrameFlags_Readable      = 0x04; /* CopyTo in `format` works */
static const WMEDIAVideoFrameFlags WMEDIAVideoFrameFlags_ReadableRGBA  = 0x08;
static const WMEDIAVideoFrameFlags WMEDIAVideoFrameFlags_Importable    = 0x10; /* externalImage is non-zero */
static const WMEDIAVideoFrameFlags WMEDIAVideoFrameFlags_HardwareBacked= 0x20;
/* 0x40 Protected: reserved */
```

### 3.3 Structures

In-structs (guest to host; all start with `nextInChain`, all have INIT macros):

```c
typedef struct WMEDIAInstanceDescriptor {
    WMEDIAChainedStruct* nextInChain;
    uint32_t abiVersion;                       /* INIT: WMEDIA_ABI_VERSION; 0 = this version */
    size_t requiredFeatureCount;
    const WMEDIAFeatureName* requiredFeatures; /* missing one: CreateInstance answers Unsupported */
    WMEDIAStringView applicationId;            /* names audio streams to the system mixer */
} WMEDIAInstanceDescriptor;

typedef struct WMEDIASupportQuery {
    WMEDIAChainedStruct* nextInChain;
    WMEDIACodecKind kind;
    WMEDIAStringView codec;          /* WebCodecs registry string: "avc1.640028", "vp09.00.40.08", "mp4a.40.2", "opus" */
    uint32_t codedWidth, codedHeight;/* video; 0 = unknown */
    uint32_t framerateMilli;         /* frames per 1000 s; 0 = unknown */
    uint32_t bitrate;                /* bits per second; 0 = unknown */
    uint32_t sampleRate, channelCount; /* audio */
    WMEDIAColorSpace colorSpace;     /* HDR queries set transfer = 16 or 18 */
    WMEDIAHardwarePreference hardware;
} WMEDIASupportQuery;

typedef struct WMEDIAVideoDecoderConfig {
    WMEDIAChainedStruct* nextInChain;        /* reserved: TargetDevice (2.2) */
    WMEDIAStringView codec;
    const void* description;                 /* avcC, hvcC, av1C ...; NULL = in-band (Annex B) */
    size_t descriptionSize;
    uint32_t codedWidth, codedHeight;        /* 0 = from the stream */
    uint32_t displayAspectWidth, displayAspectHeight; /* 0 = from the stream */
    WMEDIAColorSpace colorSpace;             /* overrides in-band values where not 2/0 */
    WMEDIAHardwarePreference hardware;
    WMEDIAVideoDecoderFlags flags;
    WMEDIAFrameUsage frameUsage;
    uint32_t maxOpenFrames;                  /* requested; 0 = host default (8). The host states the real one */
    uint32_t rotation;                       /* 0, 90, 180, 270: copied to output frames */
} WMEDIAVideoDecoderConfig;

typedef struct WMEDIAAudioDecoderConfig {
    WMEDIAChainedStruct* nextInChain;
    WMEDIAStringView codec;
    const void* description;                 /* AudioSpecificConfig, OpusHead, FLAC/Vorbis headers */
    size_t descriptionSize;
    uint32_t sampleRate, channelCount;       /* as WebCodecs: ignored or overridden for some codecs */
    uint32_t maxOpenData;                    /* requested; 0 = host default (32) */
} WMEDIAAudioDecoderConfig;

typedef struct WMEDIAChunk {                 /* one access unit / frame / packet, never partial */
    WMEDIAChainedStruct* nextInChain;        /* reserved: ChunkEncryption (2.2)        offset 0  */
    const void* data;                        /*                                        offset 4  */
    size_t size;                             /*                                        offset 8  */
    WMEDIAChunkFlags flags;                  /*                                        offset 12 */
    int64_t timestamp;                       /* presentation time, microseconds        offset 16 */
    uint64_t duration;                       /* microseconds, if HasDuration           offset 24 */
    uint64_t cookie;                         /* returned on the output                 offset 32 */
} WMEDIAChunk;                               /* size 40, align 8 */

typedef struct WMEDIAPlaneLayout { uint32_t offset; uint32_t stride; } WMEDIAPlaneLayout;
typedef struct WMEDIARect { uint32_t x, y, width, height; } WMEDIARect;

typedef struct WMEDIAVideoFrameCopyOptions {
    WMEDIAChainedStruct* nextInChain;
    WMEDIAPixelFormat format;        /* Opaque(0) = the frame's own format; else RGBA, RGBX, BGRA, BGRX */
    WMEDIARect rect;                 /* width 0 = the visible rectangle; must be sample-aligned */
    uint32_t planeCount;             /* 0 = tightly packed, host chooses; else `planes` is the layout to use */
    WMEDIAPlaneLayout planes[4];
} WMEDIAVideoFrameCopyOptions;

typedef struct WMEDIAAudioDataCopyOptions {
    WMEDIAChainedStruct* nextInChain;
    WMEDIAAudioSampleFormat format;  /* F32 and F32Planar always work */
    uint32_t planeIndex;             /* planar formats: the channel; else 0 */
    uint32_t frameOffset;
    uint32_t frameCount;             /* 0 = to the end */
} WMEDIAAudioDataCopyOptions;

typedef struct WMEDIAAudioOutputDescriptor {
    WMEDIAChainedStruct* nextInChain;        /* reserved: AudioOutputTimebase, device selection */
    uint32_t sampleRate;                     /* 0 = the device's preferred rate; else the host resamples */
    uint32_t channelCount;                   /* 1 or 2 in v0 */
    uint64_t channelMask;                    /* 0 = default layout; SMPTE-order mask, reserved for > 2 */
    WMEDIAAudioSampleFormat format;          /* F32, or S16 with the feature */
    uint32_t bufferFrames;                   /* ring capacity requested; 0 = default (500 ms); clamped */
    uint32_t writableThreshold;              /* free frames at which AudioOutputWritable is queued; 0 = half */
    uint32_t latencyHint;                    /* 0 playback (default), 1 interactive */
} WMEDIAAudioOutputDescriptor;
```

Out-structs (host to guest; fixed forever; fixed-width fields only, so the same
layout is used inside event records):

```c
typedef struct WMEDIAInstanceInfo {
    uint32_t hostKind;             /* 1 native, 2 browser, 3 headless */
    uint32_t abiVersion;           /* the host's newest */
    uint32_t maxChunkBytes;        /* per Decode */
    uint32_t maxPendingRequests;
    uint32_t defaultMaxOpenFrames;
    uint32_t reserved;
} WMEDIAInstanceInfo;              /* size 24 */

typedef struct WMEDIASupportInfo {
    WMEDIASupportClass supportClass;
    WMEDIASupportFlags flags;
    uint32_t maxInstancesHint;     /* 0 = unknown */
    uint32_t reserved;
} WMEDIASupportInfo;               /* size 16 */

typedef struct WMEDIADecoderState {
    WMEDIADecoderStateValue state;
    uint32_t epoch;                /* bumped by Reset and by an interruption */
    uint32_t configSerial;         /* number of the configuration in effect; 0 = none */
    uint32_t flags;                /* 0x1 KeyRequired, 0x2 StalledOnOutputs, 0x4 Draining */
    uint32_t queued;               /* chunks accepted and not yet output, dropped or discarded */
    uint32_t inputCapacity;
    uint32_t open;                 /* frames / audio data held by handles or unread records */
    uint32_t maxOpen;
    WMEDIASupportClass supportClass; /* what is decoding right now */
    uint32_t reserved;
} WMEDIADecoderState;              /* size 40 */

typedef struct WMEDIAVideoFrameInfo {   /* offsets are also the wire layout inside VideoFrameOutput */
    int64_t  timestamp;            /*  0  microseconds, from the chunk */
    uint64_t duration;             /*  8  if HasDuration */
    uint64_t cookie;               /* 16  from the chunk */
    uint64_t externalImage[2];     /* 24  section 6; {0,0} = not importable */
    WMEDIAVideoFrameFlags flags;   /* 40 */
    WMEDIAPixelFormat format;      /* 44 */
    uint32_t codedWidth;           /* 48 */
    uint32_t codedHeight;          /* 52 */
    uint32_t visibleX;             /* 56 */
    uint32_t visibleY;             /* 60 */
    uint32_t visibleWidth;         /* 64 */
    uint32_t visibleHeight;        /* 68 */
    uint32_t displayWidth;         /* 72  after aspect ratio and rotation */
    uint32_t displayHeight;        /* 76 */
    uint32_t rotation;             /* 80  degrees clockwise, applied before flip */
    WMEDIAColorSpace colorSpace;   /* 84 */
    uint32_t bitDepth;             /* 88  8, 10, 12; informative for Opaque */
    uint32_t reserved;             /* 92 */
} WMEDIAVideoFrameInfo;            /* size 96, align 8 */

typedef struct WMEDIAAudioDataInfo {
    int64_t  timestamp;            /*  0  microseconds; already moved past trimmed priming frames */
    uint64_t duration;             /*  8 */
    uint64_t cookie;               /* 16 */
    uint32_t flags;                /* 24 */
    WMEDIAAudioSampleFormat format;/* 28  the block's own format; CopyTo converts */
    uint32_t sampleRate;           /* 32  may differ from the config (HE-AAC doubles it, webcodecs §4) */
    uint32_t channelCount;         /* 36 */
    uint32_t frameCount;           /* 40 */
    uint32_t reserved;             /* 44 */
} WMEDIAAudioDataInfo;             /* size 48, align 8 */

typedef struct WMEDIAAudioOutputInfo {
    uint32_t preferredSampleRate;  /* the device's mix rate: open at this to avoid the host resampler */
    uint32_t maxChannelCount;
    uint32_t minBufferFrames, defaultBufferFrames, maxBufferFrames; /* at preferredSampleRate */
    uint32_t flags;                /* 0x1 GestureRequired: Start will answer with state Blocked */
    uint64_t outputLatency;        /* ns, current estimate */
} WMEDIAAudioOutputInfo;           /* size 32 */

typedef struct WMEDIAAudioPosition {
    uint64_t framesWritten;        /*  0  accepted by Write since creation (Discard does not rewind it) */
    uint64_t framesPlayed;         /*  8  of those, how many have been HEARD, by the host's best estimate.
                                          Counts only the guest's frames: silence for an underrun is not in it */
    uint64_t hostTime;             /* 16  ns, clock of wmediaInstanceGetTime, at which framesPlayed was true */
    uint64_t outputLatency;        /* 24  ns, ring exit to ear; already applied to framesPlayed; informative */
    uint64_t underrunFrames;       /* 32  silence inserted while Running with an empty ring */
    uint32_t underrunCount;        /* 40 */
    WMEDIAAudioOutputState state;  /* 44 */
    uint32_t flags;                /* 48  0x1 Estimated: the platform gave no timestamp, hostTime is the query time */
    uint32_t sampleRate;           /* 52  the stream's rate (what Write is counted in) */
    uint32_t deviceSampleRate;     /* 56 */
    uint32_t bufferFrames;         /* 60  ring capacity actually given */
    uint32_t queuedFrames;         /* 64  in the ring now; writable = bufferFrames - queuedFrames */
    uint32_t deviceGeneration;     /* 68  bumps on every device change */
} WMEDIAAudioPosition;             /* size 72, align 8 */
```

`framesPlayed` means *heard*: the answer to output-sync Open question 10 is
fixed in the ABI, and a backend that can only report "handed to the device"
subtracts its latency before answering.

### 3.4 Functions

43 imports. "Blocks" is no for every function except `WaitEvents`: every other
call returns after bounded host work and never waits for a decoder, a device or
the GPU. `InvalidHandle` and `InvalidArgument` apply to all and are not
repeated. A call on a closed scope traps, as in gui (siblings §5).

```c
/* ---- Global (4) --------------------------------------------------------- */
WMEDIA_IMPORT(wmediaGetVersion)   uint32_t   wmediaGetVersion(void);                 /* stub_result: exception; 0 = no host */
WMEDIA_IMPORT(wmediaHasFeature)   WMEDIABool wmediaHasFeature(WMEDIAFeatureName feature); /* stub_result: exception */
WMEDIA_IMPORT(wmediaGetFeatures)  WMEDIAStatus wmediaGetFeatures(size_t capacity, WMEDIAFeatureName* features, size_t* count);
WMEDIA_IMPORT(wmediaCreateInstance)
WMEDIAStatus wmediaCreateInstance(const WMEDIAInstanceDescriptor* descriptor, WMEDIAInstance* instance);

/* ---- WMEDIAInstance (12) ------------------------------------------------ */
WMEDIA_IMPORT(wmediaInstanceDestroy)    void wmediaInstanceDestroy(WMEDIAInstance instance);
WMEDIA_IMPORT(wmediaInstanceGetInfo)    WMEDIAStatus wmediaInstanceGetInfo(WMEDIAInstance instance, WMEDIAInstanceInfo* info);
WMEDIA_IMPORT(wmediaInstancePollEvents) WMEDIAStatus wmediaInstancePollEvents(WMEDIAInstance instance, void* buffer, size_t capacity, size_t* written);
WMEDIA_IMPORT(wmediaInstanceWaitEvents) WMEDIAStatus wmediaInstanceWaitEvents(WMEDIAInstance instance, uint64_t timeout, WMEDIAWaitReasons* reasons); /* May block. */
WMEDIA_IMPORT(wmediaInstanceWake)       WMEDIAStatus wmediaInstanceWake(WMEDIAInstance instance);
WMEDIA_IMPORT(wmediaInstanceGetTime)    WMEDIAStatus wmediaInstanceGetTime(WMEDIAInstance instance, uint64_t* time);

WMEDIA_IMPORT(wmediaInstanceGetSupport)
WMEDIAStatus wmediaInstanceGetSupport(WMEDIAInstance instance, const WMEDIASupportQuery* query, WMEDIASupportInfo* info);
WMEDIA_IMPORT(wmediaInstanceRequestSupport)
WMEDIAStatus wmediaInstanceRequestSupport(WMEDIAInstance instance, size_t queryCount, const WMEDIASupportQuery* queries, uint64_t tag);

WMEDIA_IMPORT(wmediaInstanceCreateVideoDecoder)
WMEDIAStatus wmediaInstanceCreateVideoDecoder(WMEDIAInstance instance, WMEDIAVideoDecoder* decoder);
WMEDIA_IMPORT(wmediaInstanceCreateAudioDecoder)
WMEDIAStatus wmediaInstanceCreateAudioDecoder(WMEDIAInstance instance, WMEDIAAudioDecoder* decoder);
WMEDIA_IMPORT(wmediaInstanceGetAudioOutputInfo)
WMEDIAStatus wmediaInstanceGetAudioOutputInfo(WMEDIAInstance instance, WMEDIAAudioOutputInfo* info);
WMEDIA_IMPORT(wmediaInstanceCreateAudioOutput)
WMEDIAStatus wmediaInstanceCreateAudioOutput(WMEDIAInstance instance, const WMEDIAAudioOutputDescriptor* descriptor, WMEDIAAudioOutput* output);

/* ---- WMEDIAVideoDecoder (6) --------------------------------------------- */
WMEDIA_IMPORT(wmediaVideoDecoderConfigure) WMEDIAStatus wmediaVideoDecoderConfigure(WMEDIAVideoDecoder decoder, const WMEDIAVideoDecoderConfig* config);
WMEDIA_IMPORT(wmediaVideoDecoderDecode)    WMEDIAStatus wmediaVideoDecoderDecode(WMEDIAVideoDecoder decoder, const WMEDIAChunk* chunk);
WMEDIA_IMPORT(wmediaVideoDecoderDrain)     WMEDIAStatus wmediaVideoDecoderDrain(WMEDIAVideoDecoder decoder, uint64_t tag);
WMEDIA_IMPORT(wmediaVideoDecoderReset)     WMEDIAStatus wmediaVideoDecoderReset(WMEDIAVideoDecoder decoder, uint32_t* epoch);
WMEDIA_IMPORT(wmediaVideoDecoderGetState)  WMEDIAStatus wmediaVideoDecoderGetState(WMEDIAVideoDecoder decoder, WMEDIADecoderState* state);
WMEDIA_IMPORT(wmediaVideoDecoderDestroy)   void wmediaVideoDecoderDestroy(WMEDIAVideoDecoder decoder);

/* ---- WMEDIAAudioDecoder (6): the same six verbs -------------------------- */
WMEDIA_IMPORT(wmediaAudioDecoderConfigure) WMEDIAStatus wmediaAudioDecoderConfigure(WMEDIAAudioDecoder decoder, const WMEDIAAudioDecoderConfig* config);
WMEDIA_IMPORT(wmediaAudioDecoderDecode)    WMEDIAStatus wmediaAudioDecoderDecode(WMEDIAAudioDecoder decoder, const WMEDIAChunk* chunk);
WMEDIA_IMPORT(wmediaAudioDecoderDrain)     WMEDIAStatus wmediaAudioDecoderDrain(WMEDIAAudioDecoder decoder, uint64_t tag);
WMEDIA_IMPORT(wmediaAudioDecoderReset)     WMEDIAStatus wmediaAudioDecoderReset(WMEDIAAudioDecoder decoder, uint32_t* epoch);
WMEDIA_IMPORT(wmediaAudioDecoderGetState)  WMEDIAStatus wmediaAudioDecoderGetState(WMEDIAAudioDecoder decoder, WMEDIADecoderState* state);
WMEDIA_IMPORT(wmediaAudioDecoderDestroy)   void wmediaAudioDecoderDestroy(WMEDIAAudioDecoder decoder);

/* ---- WMEDIAVideoFrame (5) ----------------------------------------------- */
WMEDIA_IMPORT(wmediaVideoFrameGetInfo) WMEDIAStatus wmediaVideoFrameGetInfo(WMEDIAVideoFrame frame, WMEDIAVideoFrameInfo* info);
WMEDIA_IMPORT(wmediaVideoFrameClone)   WMEDIAStatus wmediaVideoFrameClone(WMEDIAVideoFrame frame, WMEDIAVideoFrame* clone);
WMEDIA_IMPORT(wmediaVideoFrameClose)   void wmediaVideoFrameClose(WMEDIAVideoFrame frame);
WMEDIA_IMPORT(wmediaVideoFrameCopyTo)
WMEDIAStatus wmediaVideoFrameCopyTo(WMEDIAVideoFrame frame, const WMEDIAVideoFrameCopyOptions* options,
                                    void* buffer, size_t capacity, size_t* size,
                                    WMEDIAPlaneLayout* planes /* room for 4, may be NULL */, uint32_t* planeCount);
WMEDIA_IMPORT(wmediaVideoFrameRequestPixels)
WMEDIAStatus wmediaVideoFrameRequestPixels(WMEDIAVideoFrame frame, const WMEDIAVideoFrameCopyOptions* options, uint64_t tag);

/* ---- WMEDIAAudioData (3) ------------------------------------------------ */
WMEDIA_IMPORT(wmediaAudioDataGetInfo) WMEDIAStatus wmediaAudioDataGetInfo(WMEDIAAudioData data, WMEDIAAudioDataInfo* info);
WMEDIA_IMPORT(wmediaAudioDataCopyTo)
WMEDIAStatus wmediaAudioDataCopyTo(WMEDIAAudioData data, const WMEDIAAudioDataCopyOptions* options,
                                   void* buffer, size_t capacity, size_t* size);
WMEDIA_IMPORT(wmediaAudioDataClose)   void wmediaAudioDataClose(WMEDIAAudioData data);

/* ---- WMEDIAAudioOutput (7) ---------------------------------------------- */
WMEDIA_IMPORT(wmediaAudioOutputWrite)
WMEDIAStatus wmediaAudioOutputWrite(WMEDIAAudioOutput output, const void* frames, size_t frameCount, size_t* written);
WMEDIA_IMPORT(wmediaAudioOutputGetPosition) WMEDIAStatus wmediaAudioOutputGetPosition(WMEDIAAudioOutput output, WMEDIAAudioPosition* position);
WMEDIA_IMPORT(wmediaAudioOutputStart)       WMEDIAStatus wmediaAudioOutputStart(WMEDIAAudioOutput output);
WMEDIA_IMPORT(wmediaAudioOutputPause)       WMEDIAStatus wmediaAudioOutputPause(WMEDIAAudioOutput output);
WMEDIA_IMPORT(wmediaAudioOutputDiscard)     WMEDIAStatus wmediaAudioOutputDiscard(WMEDIAAudioOutput output, uint64_t* discardedFrames);
WMEDIA_IMPORT(wmediaAudioOutputSetVolume)   WMEDIAStatus wmediaAudioOutputSetVolume(WMEDIAAudioOutput output, float gain);
WMEDIA_IMPORT(wmediaAudioOutputDestroy)     void wmediaAudioOutputDestroy(WMEDIAAudioOutput output);
```

Per-function contract:

| Function | What it does, and the statuses that matter |
|---|---|
| `GetVersion` / `HasFeature` / `GetFeatures` | gui semantics. A feature is "the host can and the embedder allows" (siblings §1) |
| `CreateInstance` | `Unsupported`: other ABI version or a required feature is missing. `LimitExceeded`: instances |
| `InstanceDestroy` | destroys decoders, outputs, frames, audio data; pending requests complete `Cancelled` and are dropped with the queue |
| `InstancePollEvents` | gui semantics: whole records, oldest first; buffer 8-aligned and at least `WMEDIA_MAX_EVENT_SIZE`; never blocks |
| `InstanceWaitEvents` | gui semantics: returns for a record, a wake, the timeout, or `Interrupted`. The only blocking import. Natively parks in 50 ms slices; in a browser 8 ms slices, or suspends with JSPI when the embedder enabled suspending waits (siblings §3a) |
| `InstanceWake` | sticky until taken |
| `InstanceGetTime` | the clock of every `hostTime` and record timestamp. **Documented to be the clock of `wguiInstanceGetTime`**: the WASI monotonic clock where the host can (`GUI/include/wasmer/gui.h:2343-2348`) |
| `InstanceGetSupport` | `Success`: `info` written from the host's table. `Pending`: this host must ask first (a browser); call `RequestSupport` and read again. Never `Pending` with feature `SupportSync`. A malformed codec string is `InvalidArgument`; an unknown or disallowed codec is `Success` with class `None` |
| `InstanceRequestSupport` | probes up to 64 queries, completes with one `RequestCompleted {tag, kind = Support}`; afterwards `GetSupport` answers each from the cache until a `SupportChanged` record. `LimitExceeded`: too many pending requests |
| `InstanceCreateVideoDecoder` / `...AudioDecoder` | makes an Unconfigured decoder; allocates no platform session. `Denied`: policy. `LimitExceeded`: decoders. `Unsupported`: feature absent |
| `...DecoderConfigure` | an ordered control message. `Success` = accepted and queued; the outcome is one `DecoderConfigured` record. `InvalidArgument`: unparseable codec string, description larger than 64 KiB. `Lost`: decoder Failed |
| `...DecoderDecode` | copies the chunk out of guest memory before returning. `WouldBlock`: input full, chunk not taken. `KeyRequired`: not taken. `InvalidState`: no configuration accepted, or the last one failed. `LimitExceeded`: `size > maxChunkBytes`. `Lost` |
| `...DecoderDrain` | an ordered control message; completes with one `RequestCompleted {tag, kind = Drain}` after every earlier output. `InvalidState`, `LimitExceeded` (requests), `Lost` |
| `...DecoderReset` | immediate; writes the new epoch. Works in every state but Failed (`Lost`). Section 5.2 |
| `...DecoderGetState` | a snapshot; works in state Failed too |
| `...DecoderDestroy` | unread records of the decoder are removed and their frames closed; frames the guest already holds stay valid; pending drains complete `Cancelled` |
| `VideoFrameGetInfo` | the same 96 bytes the output record carried, with this handle's own `externalImage` |
| `VideoFrameClone` | a second handle on the same picture; `LimitExceeded` beyond 4 clones of one picture [I: bound chosen to cap table growth] |
| `VideoFrameClose` | drops this handle; the picture returns to its decoder when no handle and no GPU use remains (section 6.4) |
| `VideoFrameCopyTo` | `Success`: pixels, `size`, `planes`, `planeCount` written. `BufferTooSmall`: `size` written only. `Pending`: pixels are not in host memory yet; call `RequestPixels` with the same options and call again after it completes. `Unsupported`: Opaque frame with `format = 0`, or a conversion the host lacks. `Denied`: policy forbids readback |
| `VideoFrameRequestPixels` | completes with `RequestCompleted {tag, kind = Pixels}`; the fetched pixels stay with the handle until it is closed or the next request with other options |
| `AudioDataGetInfo` / `CopyTo` / `Close` | `CopyTo` is always synchronous (it is in WebCodecs too, webcodecs §4); `BufferTooSmall` as above; `Unsupported` for S16 without the feature |
| `InstanceGetAudioOutputInfo` | `Unsupported` without feature `AudioOutput` |
| `InstanceCreateAudioOutput` | created `Paused` with an empty ring. `Denied`, `LimitExceeded`, `Unsupported` (channel count, format) |
| `AudioOutputWrite` | copies up to `frameCount` frames into the host ring and writes how many were taken; a full ring is `Success` with `written = 0`, never an error. Works in every state but NoDevice (`Lost`) |
| `AudioOutputGetPosition` | one consistent snapshot (section 7.3) |
| `AudioOutputStart` | `Success` even when the state becomes `Blocked`; an `AudioOutputChanged` record follows either way |
| `AudioOutputPause` | stops consumption; the ring and `framesPlayed` are kept |
| `AudioOutputDiscard` | drops frames queued in the ring and not yet handed to the device; writes how many |
| `AudioOutputSetVolume` | linear gain 0.0 to 1.0, applied by the host with a short ramp |

---

## 4. Event records

### 4.1 Wire format

gui's rules, unchanged: little-endian, 8-byte aligned, fixed-width fields, no
implicit padding, fixed part a multiple of 8, total at most
`WMEDIA_MAX_EVENT_SIZE`; unknown or longer records are stepped over by `size`
(siblings §2 "Layout rules").

```c
typedef struct WMEDIAEventHeader {   /* 32 bytes */
    uint32_t size;        /*  0  whole record */
    uint32_t type;        /*  4  WMEDIAEventType */
    uint32_t flags;       /*  8  0x1 Synthetic, 0x2 Coalesced (gui's values) */
    uint32_t source;      /* 12  the decoder or audio output the record is about, or 0 */
    uint64_t timestamp;   /* 16  ns, clock of wmediaInstanceGetTime, when queued; never decreases */
    uint32_t epoch;       /* 24  the source decoder's epoch when the record was produced; 0 otherwise */
    uint32_t sequence;    /* 28  counts the records this instance has been given */
} WMEDIAEventHeader;
```

The header has gui's size and field order; `window` became `source` and
`device` became `epoch`.

| Type | Value | Kind | Size | Fields after the header |
|---|---|---|---|---|
| `EventsLost` | 0x01 | reserved | 48 | `u32 count; u32 reserved; u64 classes`. Never produced in v0 (4.3) |
| `RequestCompleted` | 0x02 | owed | 48 | `u64 tag; u32 kind; u32 status`. kind: 1 Support, 2 Drain, 3 Pixels |
| `SupportChanged` | 0x03 | mailbox (instance) | 32 | none. The support cache was emptied: ask again |
| `DecoderConfigured` | 0x10 | owed | 56 | `u32 status; u32 configSerial; u32 supportClass; u32 supportFlags; u32 maxOpen; u32 inputCapacity` |
| `DecoderProgress` | 0x11 | mailbox (decoder) | 56 | `u32 progress; u32 queued; u32 inputCapacity; u32 open; u32 maxOpen; u32 reserved`. progress bits: 0x1 InputReady, 0x2 StalledOnOutputs |
| `VideoFrameOutput` | 0x12 | owed | 136 | `u32 frame; u32 reserved; WMEDIAVideoFrameInfo info` (96 bytes at offset 40) |
| `AudioDataOutput` | 0x13 | owed | 88 | `u32 data; u32 reserved; WMEDIAAudioDataInfo info` (48 bytes at offset 40) |
| `ChunkDropped` | 0x14 | mailbox (decoder) | 64 | `u32 count; u32 reason; i64 firstTimestamp; i64 lastTimestamp; u64 lastCookie`. reason is a `WMEDIAStatus` |
| `DecoderInterrupted` | 0x15 | mailbox (decoder) | 48 | `u32 reason; u32 discardedChunks; u32 supportClass; u32 reserved`. reason: 1 SessionLost, 2 Reclaimed, 3 DataError, 4 Fallback, 5 DeviceLost |
| `DecoderFailed` | 0x16 | owed (one per decoder) | 40 | `u32 status; u32 reserved` |
| `AudioOutputWritable` | 0x20 | mailbox (output) | 40 | `u32 writableFrames; u32 reserved` |
| `AudioOutputChanged` | 0x21 | mailbox (output) | 56 | `u32 changes; u32 state; u32 deviceSampleRate; u32 deviceGeneration; u64 outputLatency`. changes bits: 0x1 State, 0x2 Device, 0x4 Latency, 0x8 Underrun |

Reserved type ranges: 0x30-0x3F encoders, 0x40-0x4F capture, 0x50-0x5F
renderer and layer, 0x60-0x6F key systems.

### 4.2 Two kinds of record

- **Owed** records are never dropped and never merged. Each is the only
  carrier of something the guest must receive: a handle it now owns, or the
  single completion of something it asked for.
- **Mailbox** records hold state. There is one slot per (source, type); a new
  value overwrites the unread one, bit fields are OR-ed, counters are summed,
  and the header gets `Coalesced`. This is gui's treatment of motion, sizes and
  redraws (siblings §3a "Queue discipline").

### 4.3 Overflow: prevented by admission, not repaired afterwards

gui repairs an overflow with `EventsLost` plus corrective records, because
input is produced by a user the host cannot slow down. Every producer in v0 can
be slowed down, so the queue cannot overflow [I: design choice]:

- `VideoFrameOutput` / `AudioDataOutput`: a decoder stops emitting when
  `open == maxOpen`, and **an unread output record counts as open**.
- `RequestCompleted`: at most `maxPendingRequests` requests are outstanding per
  instance; the next one is refused with `LimitExceeded`.
- `DecoderConfigured`: at most 4 `Configure` calls may be unanswered per
  decoder; the fifth is `LimitExceeded`.
- `DecoderFailed`: at most one per decoder.
- Mailboxes: one slot each.

So the queue's worst case is a sum of embedder limits, and the host sizes it
from them at instance creation. `EventsLost` keeps its number for record types
added later that cannot be admitted this way (capture).

### 4.4 Ordering guarantees

1. Records are delivered in queue order; `timestamp` never decreases;
   `sequence` increases by one per delivered record.
2. Per decoder, output records are in **presentation order as the codec
   defines it**; the host reorders (section 5.1).
3. Every accepted `Configure` produces exactly one `DecoderConfigured`. Outputs
   of chunks submitted before that `Configure` precede it; outputs of chunks
   submitted after it follow it.
4. Every accepted `Drain` produces exactly one `RequestCompleted`, after every
   output of every chunk submitted before it.
5. `DecoderInterrupted` with epoch `e` precedes every record with epoch `e`.
6. After `Reset` returns epoch `e`, no unread record of that decoder with an
   older epoch remains in the queue, and none will be queued.
7. A mailbox record keeps the queue position of its first unread value.
8. `DecoderFailed` is the last record of its decoder.

### 4.5 Epochs

`epoch` is a per-decoder `u32` starting at 1. It is bumped by `Reset` (by the
guest) and by an interruption (by the host), and by nothing else. `Configure`
does **not** bump it: a quality switch must keep earlier frames valid
(nauta-consumer §5.5); `configSerial` counts configurations instead.

The guest's rule is one comparison. For each decoder it keeps the newest epoch
it has **learned**: the value `Reset` wrote, or the `epoch` of a
`DecoderInterrupted` record it has read. A record whose `header.epoch` is lower
is stale: its handle is live and is the guest's to close, and nothing else in
it is to be used.

- After `Reset`: a second guest thread may have copied a record out a moment
  earlier. That record is stale by the rule. Records nobody had read are
  removed by `Reset` and their frames closed by the host, atomically under the
  queue lock.
- After an interruption: outputs produced before it sit *ahead* of the
  `DecoderInterrupted` record in the queue (rule 5), so the guest reads them
  while it still knows the old epoch and they are valid pictures. The host
  removes nothing.
- Two interruptions merged in the mailbox while unread void the pictures
  output between them (the guest learns the second epoch first). That costs a
  few frames in a case that already costs a re-feed.

This replaces "stale outputs identified by convention" (prior-art §14
mistake 6) and does not depend on the outcome of WebCodecs PR #969
(webcodecs §1.2 point 4).

### 4.6 Backpressure rules

| Resource | Bound | What the guest sees at the bound | What ends it |
|---|---|---|---|
| Decoder input | `inputCapacity` chunks (default 16) and 16 MiB of queued bytes | `Decode` answers `WouldBlock`; the chunk was not taken | `DecoderProgress` with `InputReady`, queued once occupancy falls to half |
| Open outputs | `maxOpen` per decoder, stated in `DecoderConfigured` | the decoder stops emitting; `DecoderProgress` with `StalledOnOutputs` is queued once | closing a frame or audio data |
| Audio ring | `bufferFrames` | `Write` takes fewer frames, or 0 | `AudioOutputWritable` when free space rises to `writableThreshold` |
| Requests | `maxPendingRequests` (default 256) | `LimitExceeded` | a `RequestCompleted` |

The invariant, in place of FFmpeg's "never `EAGAIN` on both sides"
(prior-art §15a): **after `WouldBlock`, a `DecoderProgress` record with
`InputReady` arrives without any further call, unless `StalledOnOutputs` is
set, in which case it arrives after the guest closes an output.** A decoder is
never stalled silently.

---

## 5. Semantics the guest can rely on

### 5.1 Reordering

- Input is in decode order; one chunk is one access unit (H.264/HEVC
  length-prefixed NAL units with a description, Annex B without; a whole VP9
  superframe; a whole AV1 temporal unit), exactly as the WebCodecs codec
  registrations say (webcodecs §2.6; apple Implication 2).
- Output is in presentation order on every host. Where the platform decoder
  emits decode order (VideoToolbox, the stateless Linux APIs) the host holds a
  reorder queue whose depth comes from the stream's parameter sets, as Firefox
  does (apple §2.3; linux §8 item 3).
- `OptimizeForLatency` asks the host to emit each picture as soon as the
  bitstream allows. It never changes the order.
- `DecoderState.queued` counts chunks accepted and not yet output, dropped or
  discarded, so it includes pictures waiting in the reorder queue. This is the
  "pending inside the decoder" number WebCodecs lacks (webcodecs §8.3 item 8).
- The host passes timestamps through and does not sort by them. For a stream
  whose timestamps are consistent with its picture order (every container),
  output timestamps increase between key chunks.

### 5.2 Drain versus reset

| | `Drain(tag)` | `Reset(&epoch)` |
|---|---|---|
| Purpose | end of stream; "emit everything" | seek; "throw everything away" |
| Ordering | queued behind earlier calls | immediate, ahead of everything queued |
| Pending pictures | all are output, then `RequestCompleted` | discarded with the reorder queue and all queued chunks |
| Unread output records | stay | removed, frames closed by the host |
| Pending drains | n/a | complete `Cancelled` |
| Configuration | kept | **kept** (the last accepted `Configure`, even one not yet applied) |
| Epoch | unchanged | bumped |
| Next chunk | must be a key chunk | must be a key chunk |
| While the guest holds `maxOpen` outputs | waits, with `StalledOnOutputs` | unaffected |

Keeping the configuration across `Reset` departs from WebCodecs, where
`reset()` returns to unconfigured (webcodecs §1.2). The reason is measured in
this repository: a seek today destroys and reopens the decoder
(nauta-consumer §5.7). The browser host implements it as `reset()` followed by
`configure(saved)` and does not surface the intermediate state.

### 5.3 Reconfigure mid-stream

`Configure` on a Configured decoder is the MSE quality switch. It is ordered:
the host drains the old configuration (every picture of earlier chunks is
output), applies the new one, emits `DecoderConfigured`, and then requires a
key chunk. Frames of the old configuration stay valid and keep their own size
and colour; every frame is self-describing (prior-art Implication 6), so the
guest runs no format-change protocol. Per backend: VideoToolbox asks
`VTDecompressionSessionCanAcceptFormatDescription` and otherwise drains and
makes a new session (apple §2.1); a Media Foundation transform gets a drain and
a new input type (windows Implication 5); the browser host awaits `flush()`
then calls `configure()` [I: `flush` first, so that no picture is lost at the
switch].

A `Configure` whose outcome is not `Success` leaves the decoder Unconfigured
and alive. Chunks accepted after it are discarded and reported by
`ChunkDropped {reason = Unsupported}`; the next `Decode` answers
`InvalidState`. The guest configures again (another codec, or software
preference) or falls back to its own decoder. Unlike WebCodecs, an unsupported
configuration does not close the object (webcodecs §1.2 point 1).

### 5.4 Decode-only pre-roll

A chunk with `DecodeOnly` is decoded and produces no record and no handle. It
does not count against `maxOpen`. Mapping: `kVTDecodeFrame_DoNotOutputFrame`
(apple §2.2); in the browser host the frame is closed in the output callback,
matched to its chunk by timestamp with ties broken first-in first-out
(nauta-consumer §5.7 notes WebCodecs has no such flag). Duplicate timestamps
inside one group of pictures with mixed `DecodeOnly` flags are the one case
where the browser host can pick the wrong frame [I].

### 5.5 Interruption: session loss, reclamation, bad data, fallback

One mechanism covers every case where the stream is fine and the decoder is
not:

1. The host discards the decoder's internal state and its queued chunks, bumps
   the epoch, and queues `DecoderInterrupted {reason, discardedChunks,
   supportClass}` (rule 5 of 4.4). Unread output records of the old epoch
   **stay** (they are valid pictures the guest was owed); only pictures never
   output are lost.
2. `Decode` answers `KeyRequired` for a non-key chunk from that moment, so a
   guest learns of it synchronously even before it reads the record.
3. The guest re-feeds from the key chunk at or before its current position,
   with `DecodeOnly` up to the position. This is what WebKit does on
   `kVTInvalidSessionErr` (apple §2.6).

| Cause | reason | Host action |
|---|---|---|
| VideoToolbox session invalidated (sleep/wake, GPU switch) (apple §2.6) | SessionLost | new session with the saved configuration |
| Browser reclaimed the codec (`QuotaExceededError`: inactive 10 s or hidden) (webcodecs §1.9) | Reclaimed | new `VideoDecoder`, `configure(saved)` |
| A chunk failed in a way that poisons later pictures; any WebCodecs `EncodingError` (webcodecs §1.2 point 2) | DataError | native: keep the session; browser: new decoder object |
| Hardware path failed, host software exists and policy and the `hardware` preference allow it | Fallback | switch; `supportClass` in the record says Software |
| The GPU device the decoder was created on is gone | DeviceLost | new decode device |

A single picture that fails without poisoning others (a missing reference the
decoder conceals) is not an interruption: it is counted in `ChunkDropped`, and
the guest adds it to its dropped-frame statistic (apple Implication 12).

If recovery is impossible (no decoder can be created any more, or
`RequireHardware` and hardware is gone) the host queues `DecoderFailed` and the
decoder is `Lost`. The guest destroys it and uses its own software decoder.

The host does **not** replay the group of pictures itself (the alternative in
apple Implication 12). Keeping compressed GOPs in the host is more host code,
and every MSE guest already holds the samples [I: scope choice for stance A].

### 5.6 Error classes

| Class | Where it shows | Decoder afterwards |
|---|---|---|
| Misuse (bad struct, wrong state, stale handle) | the call's status | unchanged |
| Wild pointer | trap, as in the siblings (siblings §2) | n/a |
| Backpressure | `WouldBlock`, short `Write` | unchanged |
| Unsupported or denied configuration | `DecoderConfigured.status` | Unconfigured, alive |
| Embedder limit | `LimitExceeded` on the call, or in `DecoderConfigured.status` when the platform has no session to give (recoverable: retry later) | unchanged / Unconfigured |
| One bad picture | `ChunkDropped` | Configured |
| Decoder state lost | `DecoderInterrupted` | Configured, key chunk required |
| Unrecoverable | `DecoderFailed`, then `Lost` on calls | Failed |

### 5.7 Frame budget and stall behaviour

- `maxOpen` is requested in the configuration and **stated by the host** in
  `DecoderConfigured`. The host guarantees at least 4 and defaults to 8 for
  video (WebKit keeps about 133 ms of decoded video, apple §2.8; this
  repository's guest queue is 12 samples, nauta-consumer §1.2) and 32 for
  audio [I: the numbers].
- Counted as open: distinct pictures referenced by a guest handle (clones of
  one picture count once) or by an unread output record. Not counted: a picture
  the guest closed that the GPU is still reading (section 6.4); those are
  bounded separately.
- The limit is the guest's, not the platform pool's. Where the platform pool is
  fixed (Media Foundation texture arrays, VA-API surfaces: output-sync §2.3,
  §2.4) the host copies a picture out of the pool before handing it out, so a
  held frame never starves the decoder's reference pictures [I: the copy is the
  Windows baseline in output-sync Implication 6].
- At the limit the decoder stalls loudly: `StalledOnOutputs` in
  `DecoderProgress` and in `GetState`. Input keeps being accepted until
  `inputCapacity`.
- Decoded bytes are charged to the scope (`MediaLimits::max_frame_bytes`); over
  it, new pictures are not output (the same stall) rather than failing the
  decoder.

---

## 6. Frame to WebGPU

### 6.1 The contract in one paragraph

wasmer-media mints, for every importable frame handle, a 128-bit unguessable
**external image id** and puts it in the output record. wasmer-webgpu gains one
import that copies "the image with this id" into a texture the guest created.
Neither header includes the other and neither host interprets the other's
handles; the id is a capability, like the surface selector that links
wasmer-gui to wasmer-webgpu (`GUI/include/wasmer/gui.h:2467-2476`,
`WGPU/include/webgpu/webgpu_wasix.h:20-37`; siblings §6). It is binary and
fixed-size, not a string, because it is used once per frame.

### 6.2 Functions, and the header each is on

`<wasmer/media.h>`: nothing new. `WMEDIAVideoFrameInfo.externalImage[2]` is the
id; flag `Importable` says it is set. The id belongs to the *handle*: a clone
has its own, and closing a handle ends its id.

`<webgpu/webgpu_wasix.h>` (module `wasmer_webgpu_v0`, `wasmer_wgpu_abi_version`
0.1 to 0.2):

```c
#define WGPUInstanceFeatureName_WasixCopyExternalImage   ((WGPUInstanceFeatureName)0x00070001)
/* reserved */
#define WGPUInstanceFeatureName_WasixExternalTexture     ((WGPUInstanceFeatureName)0x00070002)
#define WGPUInstanceFeatureName_WasixExternalImagePlanes ((WGPUInstanceFeatureName)0x00070003)

typedef struct WGPUWasixExternalImage { uint64_t id[2]; } WGPUWasixExternalImage;

typedef struct WGPUWasixCopyExternalImageSourceInfo {
    WGPUChainedStruct * nextInChain;
    WGPUWasixExternalImage image;
    uint32_t originX, originY;       /* in the image as displayed (after crop, aspect, rotation, flip) */
    WGPUBool flipY;
} WGPUWasixCopyExternalImageSourceInfo;

typedef struct WGPUWasixCopyExternalImageDestInfo {
    WGPUChainedStruct * nextInChain;
    WGPUTexture texture;             /* CopyDst | RenderAttachment, 2D, single-sampled */
    uint32_t mipLevel;
    WGPUOrigin3D origin;
    WGPUTextureAspect aspect;
    WGPUPredefinedColorSpace colorSpace;   /* SRGB (default) or DisplayP3 */
    WGPUBool premultipliedAlpha;
} WGPUWasixCopyExternalImageDestInfo;

/* Copies with colour conversion, on the GPU where the host can. The image is captured when the
 * call returns: the frame may be closed right after it. WGPUStatus_Error: the id names nothing
 * (closed or never minted), the host has no image provider, or the copy could not be made.
 * Texture misuse is a validation error on the device, as for any queue operation. */
WGPU_EXPORT WGPUStatus wgpuWasixQueueCopyExternalImageToTexture(
    WGPUQueue queue,
    WGPUWasixCopyExternalImageSourceInfo const * source,
    WGPUWasixCopyExternalImageDestInfo const * destination,
    WGPUExtent3D const * copySize) WGPU_FUNCTION_ATTRIBUTE;
```

Semantics are those of `GPUQueue.copyExternalImageToTexture`: the source size
is the frame's display size, the result is RGB in the destination's colour
space, destinations may be `rgba8unorm`, `bgra8unorm`, `rgb10a2unorm`,
`rgba16float` (output-sync §2.1; webcodecs §5.2). The vendor prefix `0x0007`
and the extension mechanism are the ones the surface struct already uses
(`WGPU/spec/abi.json:171-215`); `instance_feature_name` is already a lenient
enum there. `WGPUStatus_Success = 1`, `WGPUStatus_Error = 2`
(`WGPU/include/webgpu/webgpu.h:903-904`).

### 6.3 Who mints what

| Step | Owner |
|---|---|
| Mint id (128 random bits) when a frame handle is created or cloned | wasmer-media host |
| Map id to the picture, while the handle is open | wasmer-media host (per `MediaScope`) |
| Resolve id at copy time | wasmer-webgpu host, through a provider the embedder installed |
| Hold the picture until the GPU is done | wasmer-webgpu host holds a reference; wasmer-media returns the picture to its pool when the last reference drops |
| Create and own the destination texture | guest |

### 6.4 Lifetime until GPU completion

1. The copy import resolves the id to a reference on the picture.
2. The host encodes its blit and submits it in call order on the guest's queue.
3. It keeps the reference until the GPU has finished that submission: wgpu
   `on_submitted_work_done`; Dawn the `EndAccess` fence; a browser needs
   nothing, the copy is "captured at the moment" of the call
   (output-sync §2.2 "Copies, sync, lifetime"; webcodecs §5.2).
4. The guest may call `wmediaVideoFrameClose` as soon as the copy import
   returns. `Close` only drops the guest's reference.
5. A picture goes back to its decoder's pool when it has no guest handle, no
   unread record and no GPU reference. On Apple this is what keeps an IOSurface
   from being recycled under Metal (apple §6.1).
6. Pictures held only by the GPU are capped per scope (default 8). Past the
   cap the copy import answers `WGPUStatus_Error` instead of pinning more: a
   stalled GPU (Safari has stalled 26.9 s after a wake, nauta-consumer §5.6)
   drops video frames, it does not exhaust decoder memory [I].

A frame outlives the device it was last copied to, so the guest re-copies the
handle it still holds after a device replacement (nauta-consumer §5.6
`refreshGPUFrame`).

### 6.5 Changes required in wasmer-webgpu

ABI and generated files:

1. `spec/abi.json`: the two structs, the function (object `queue`, in
   `suspending_imports`), three instance feature values; ABI minor 0.2.
2. Generated forwarder in `libwebgpu.a`, offset tables in
   `js/webgpu_abi.gen.js`, a manifest program so the coverage gate still reads
   "N of N" (siblings §4).

Native host (wgpu 29 and Dawn):

3. A public trait, mirroring `SurfaceProvider` (`WGPU/src/surface.rs:13-17`):

   ```rust
   pub trait ExternalImageProvider: Send + Sync + 'static {
       fn open(&self, id: [u64; 2]) -> Option<Arc<dyn ExternalImage>>;
   }
   pub trait ExternalImage: Send + Sync + 'static {
       fn info(&self) -> ExternalImageInfo;      // sizes, rects, format, colour space, rotation, flip
       fn backing(&self) -> ExternalImageBacking<'_>;
   }
   #[non_exhaustive]
   pub enum ExternalImageBacking<'a> {
       CpuPlanes { planes: &'a [Plane<'a>] },                    // v0, every platform
       #[cfg(target_vendor = "apple")] IoSurface(IoSurfaceRef),  // retained by the ExternalImage
       // later: D3D11 shared NT handle, dmabuf planes
   }
   ```
   and `WebGpuCtxBuilder::external_image_provider(Arc<dyn ExternalImageProvider>)`
   beside `surface_provider` and `event_waker` (`WGPU/src/ctx.rs:98,120`).
   wasmer-media implements it behind a cargo feature `webgpu`: the dependency
   direction gui already has (siblings §6).
4. A small host-owned pipeline per device: sample one to three plane textures,
   apply the YUV-to-RGB matrix, range, transfer and gamut for the frame's
   colour space, crop, rotate, write the destination. For `CpuPlanes` the
   planes are first written with the existing staged-upload path
   (`WGPU/src/host/upload.rs:1-41`), from host memory, not guest memory.
5. The instance feature is listed only when a provider is installed.

Browser host (`js/webgpu_host.js`):

6. `host.setExternalImageResolver((idLo, idHi) => VideoFrame | Promise<VideoFrame | null> | null)`,
   called by the import; the existing embedder method `copyExternalImage`
   (`WGPU/js/webgpu_host.js:3169-3222`) already contains the copy, the error
   scopes and the `displayWidth`/`displayHeight` sizing and becomes the body.
7. The import is suspending (JSPI), because a `VideoFrame` can only arrive in
   the device's worker through a message (section 8.3). wasmer-webgpu already
   requires JSPI in a browser (siblings §3b), so this adds no requirement.
8. Fallback inside the import when the browser lacks
   `copyExternalImageToTexture` for a `VideoFrame` (Firefox, webcodecs §5.4):
   `frame.copyTo(hostBuffer, {format: 'RGBA'})` then `queue.writeTexture`. One
   CPU readback and one upload, no trip through guest memory [I].

Neither host changes its external-texture binding refusal in v0
(`WGPU/src/host/bind.rs:88-89`); that belongs to the reserved
`WasixExternalTexture`.

### 6.6 Copies per frame and the zero-copy roadmap

"Blit" is the GPU pass that converts to RGB into the guest's texture.

| Host | v0 path | CPU copies | GPU copies | Next step (reserved) | Proven / unproven |
|---|---|---|---|---|---|
| Browser, Chrome / Safari 26 | transfer `VideoFrame` to the device's worker, `copyExternalImageToTexture` | 0 | 1 blit | `importExternalTexture` behind `WasixExternalTexture`: 0 copies, but Skia Graphite cannot consume `texture_external` (output-sync §3.1), so Nauta stays on the blit | API availability is [V] (webcodecs §5.4). Cost of the per-frame transfer, and whether a transferred frame stays GPU-side, are **unproven** (webcodecs Open question 2; output-sync Open question 6) |
| Browser, Firefox | readback + `writeTexture` inside the import | 1 | 1 upload | none until Firefox ships the copy | [I] |
| macOS, stage 1 | lock the IOSurface, host writes planes to staging, blit | 1 | 1 upload + 1 blit | stage 2 | every piece exists today (`WGPU/src/host/upload.rs`) |
| macOS, stage 2 | IOSurface planes as `MTLTexture`s (`newTextureWithDescriptor:iosurface:plane:`), wrapped with `texture_from_raw` + `create_texture_from_hal`, blit | 0 | 1 blit | `WasixExternalImagePlanes`: Graphite samples the planes directly, 0 copies | each call exists in wgpu 29.0.4 (apple §6.2); **the chain was never run** (apple Open question 4) |
| Windows | decoder slice copied on D3D11 into a shareable NV12 texture, opened on D3D12, blit | 0 | 1 copy + 1 blit | planes import removes the blit | the D3D11-to-D3D12 hand-off without fences in wgpu-hal is **unproven** (windows Open questions 1, 5); v0 on Windows may ship with `CpuPlanes` first |
| Linux | VA-API surface mapped to CPU planes, upload, blit | 1 | 1 upload + 1 blit | dmabuf import needs wgpu 30 (single-plane) or the Dawn host (linux §0 item 3) | wgpu 29 cannot import a dmabuf [V]; the js-sys pin that holds wgpu at 29 is [V] (`WGPU/Cargo.toml:49-51`) |
| Any host, software frames | `CpuPlanes`, upload, blit | 1 | 1 upload + 1 blit | none | n/a |

What v0 removes even at stage 1: the round trip of every decoded frame through
guest memory (two CPU copies natively today, three plus an upload in the tab:
nauta-consumer §1.2, §1.4), the guest's 32 MiB frame budget and its level 4.2
cap (nauta-consumer §5.7).

What v0 does not give: zero GPU copies. For Nauta natively the blit replaces a
plane upload it does today, so stage 1 is not a regression in copies and
stage 2 is a gain; the last step to parity with today's "Graphite samples the
planes" needs the reserved planes import. I state this as a cost of stance A.

---

## 7. Audio output and the clock

### 7.1 Model

Push into a host-owned ring; the host's audio callback or worklet is the only
consumer; the guest reads a position snapshot. No guest code runs on an audio
thread (prior-art §15b; output-sync §5.2; apple Implication 15).

- Formats: interleaved 32-bit float always (the one format every backend takes:
  output-sync §5.2); S16 behind a feature, converted by the host.
- Channels: 1 or 2 in v0. `channelMask` is reserved for more.
- Created `Paused`, so the guest pre-fills before `Start`.
- Default ring: 500 ms; minimum and maximum from `GetAudioOutputInfo`. 500 ms
  is what lets a guest thread stall for a few hundred milliseconds without an
  audible gap (the guest that owns the clock is allowed to be late; the host
  that owns the device is not).
- Several outputs may be open; the host mixes.

### 7.2 Resampling

The guest names a rate. If it differs from the device's, the host resamples;
`preferredSampleRate` lets a guest with its own resampler avoid a second one
(output-sync §5.2). The host never changes the hardware device's rate (cpal
does on macOS, which affects other applications: apple §7, Implication 16).
Mapping: `new AudioContext({sampleRate})` in a browser (resampled by the user
agent, output-sync §5.1); `AUTOCONVERTPCM | SRC_DEFAULT_QUALITY` on WASAPI
(windows §7); the output unit's converter on CoreAudio (apple §7, [I] there).
A decoder may output a rate other than the configured one (HE-AAC): the guest
sees it in `WMEDIAAudioDataInfo.sampleRate` and opens the output accordingly.

Playback rates other than 1.0 with pitch preservation are done in the guest in
v0 (it has the PCM); host time-stretch is reserved (feature 0x26). mse-eme
Implication 6 asks for it in the host; I leave it out as not minimal and list
it in section 14.

### 7.3 The position snapshot

`wmediaAudioOutputGetPosition` returns one consistent set (section 3.3). It is
cubeb's position plus latency and Web Audio's `getOutputTimestamp` in one call
(output-sync §5.2; prior-art §13 shape 11). Rules:

- `framesPlayed` advances only for the guest's frames and only while they are
  heard. Silence inserted for an underrun is in `underrunFrames`, not in
  `framesPlayed`, so the audio clock stops through a gap instead of running
  ahead of the sound (Chromium's `AudioClock` rule, prior-art §15b).
- `(framesPlayed, hostTime)` is a pair. Between queries the guest extrapolates:

  ```
  played(now) = min(framesWritten,
                    framesPlayed + (now - hostTime) * sampleRate / 1e9)   // only while Running
  mediaTime(now) = anchorMedia + (played(now) - anchorFrames) / sampleRate
  ```
- If a backend cannot timestamp its position, `hostTime` is the time of the
  query and flag `Estimated` is set; the guest then smooths over several
  readings [I].

### 7.4 Underrun, device change, autoplay

- **Underrun**: silence plays, the stream does not end (cubeb's mistake,
  prior-art §14 mistake 16), counters advance, and `AudioOutputChanged` with
  bit `Underrun` is queued once per run of underruns.
- **Device change**: the host re-routes to the new default device and the
  handle stays valid (the SDL3 / miniaudio model, prior-art Implication 15).
  `AudioOutputChanged` with bits `Device | Latency` carries the new rate,
  latency and `deviceGeneration`; frames in the old device's buffer are lost
  and `framesPlayed` does not count them. Bluetooth latency (100-300 ms) makes
  re-reading the position after this record mandatory (output-sync §6.3).
- **Autoplay blocked (browser)**: `Start` succeeds and the state becomes
  `Blocked`: the ring accepts frames up to its capacity, nothing is consumed,
  `framesPlayed` stands still. The page half resumes the `AudioContext` from
  the next real input event (wasmer-gui's page script already listens for
  `pointerdown`, `GUI/js/gui_page.js:1228` via output-sync §5.2) and the state
  becomes `Running` with an `AudioOutputChanged` record.
  `WMEDIAAudioOutputInfo.flags & GestureRequired` tells the guest beforehand.
  The guest then does what a browser does: rejects `play()`, or plays muted on
  the monotonic clock (output-sync §5.2 "Autoplay").
- **Interrupted / NoDevice**: `framesPlayed` stands still; the guest runs its
  monotonic-clock path, exactly as with no audio track (prior-art §13 shape
  10). The clock is never the only clock (prior-art §14 mistake 21).

### 7.5 How the guest syncs video to it, and to wasmer-gui redraws

The guest owns the media clock (output-sync §6.1). Per
`WindowRedrawRequested` (one per display refresh while visible,
`GUI/include/wasmer/gui.h:2544-2551`):

```
T_present = redraw.timestamp + refreshInterval          // v0: gui gives no predicted present time
t_media   = Running ? mediaTime(T_present)              // audio master
                    : monotonicMediaTime(T_present)     // muted, blocked, no audio track
frame     = the queued frame whose [timestamp, timestamp + duration) contains t_media
            (cadence rules are the guest's: Chromium's VideoRendererAlgorithm is the model,
             output-sync §6.2)
copy frame -> texture, draw, present; close frames older than `frame`
```

- All three inputs are on one clock: record timestamps and
  `wmediaInstanceGetTime` (media), `hostTime` (audio), the redraw record's
  timestamp (gui).
- The one missing input is the predicted present time. v0 works without it
  ("the redraw's timestamp plus one interval", which is what the guest does
  today). I ask wasmer-gui for a feature `PresentTime` that adds the predicted
  present time and interval to `WindowRedrawRequested` as a longer record: an
  additive change there, not a dependency of v0 (output-sync Implication 13).
- A hidden window gets no redraws; the guest keeps writing audio from a thread
  that does not depend on them (output-sync §5.3).

---

## 8. Browser host architecture

### 8.1 Decision

**WebCodecs objects live in a host-owned media worker, one per `MediaScope`.
Records reach the guest through shared memory and `Atomics.notify`. A
`VideoFrame` moves to the worker that owns the `GPUDevice` only when the copy
import asks for it. JSPI is not required by wasmer-media.**

The alternative, decoders in the guest's own worker with JSPI (wasmer-webgpu's
model, and what Nauta's in-tab provider does today: nauta-consumer §1.4), is
simpler to build and I reject it for one reason: output callbacks are tasks on
the owning worker's event loop (webcodecs §1.3), so a guest that runs or blocks
without suspending receives nothing, and decoding progress would depend on the
guest's main thread. That is the exact failure the stance must disprove
(nauta-consumer §5.3). Both research threads that looked at it reached the
same conclusion (prior-art Implication 4; nauta-consumer Implication 11).

### 8.2 Threads

```
 Page (Window thread)            Guest worker(s) W_g              Media worker W_m             AudioWorklet
 never blocks                    may block in Atomics.wait        host-owned, never blocks     render thread
 ┌──────────────────────┐        ┌──────────────────────────┐     ┌────────────────────────┐   ┌──────────────┐
 │ media_page.js        │        │ guest wasm               │     │ VideoDecoder           │   │ process():   │
 │  AudioContext        │        │ media imports (Rust in   │     │ AudioDecoder           │   │  128 frames  │
 │  AudioWorkletNode    │        │  the SDK module): tables,│     │ VideoFrame table       │   │  out of the  │
 │  GainNode            │        │  queue, limits, policy   │     │ output cb -> record    │   │  ring, bumps │
 │  gesture -> resume() │        │ webgpu JS host:          │     │ support probes         │   │  counters    │
 │  getOutputTimestamp, │        │  GPUDevice, GPUQueue,    │     │ copyTo for pixels      │   │              │
 │  outputLatency       │        │  copyExternalImage...    │     │                        │   │              │
 └─────────┬────────────┘        └───────┬──────────────────┘     └───────────┬────────────┘   └──────┬───────┘
           │                             │                                    │                       │
           └──────────── SDK shared memory (one SharedArrayBuffer, siblings §7) ──────────────────────┘
             event queue + epoch word · handle tables · decoder state mirrors · per-decoder input rings
             audio rings + counters + position seqlock · PCM pool · pixel staging
           W_m ──MessagePort (VideoFrame transfer)──► the worker that owns the device (W_g, or a GPU owner)
```

- **Media imports are Rust inside the SDK module**, like wasmer-gui's
  (`GUI/docs/architecture.md:241-247` via siblings §3a), so every guest thread
  runs them against one shared state and media handles work on every guest
  thread. This differs from wasmer-webgpu, whose handles are per worker
  (siblings §7).
- **W_m** is a worker the SDK starts with the same module and memory as its
  guest workers [I: the SDK already runs its module in every guest worker;
  starting one that never runs a guest is assumed possible and is checked in
  milestone G0]. It sleeps in `Atomics.waitAsync` on a command word, the
  arrangement Nauta's shared GPU owner already uses
  (`tools/wasix/browser-page/shared-gpu-owner.js:1-5` via siblings §7).

### 8.3 Data paths

**Decode (W_g, never blocks, no message).** The import copies the chunk from
guest memory into the decoder's input ring in SDK memory, bumps the write index
and notifies W_m. W_m builds an `EncodedVideoChunk` from the ring bytes (a
second copy of compressed data: tens of kilobytes) and calls `decode()`.
`WouldBlock` is computed in W_g from the ring and the mirrored
`decodeQueueSize`.

**Output (W_m to a blocked guest).** The output callback registers the
`VideoFrame` in W_m's table, writes a `VideoFrameOutput` record into the shared
queue, bumps the instance's epoch word and calls `Atomics.notify`. A guest
blocked in `wmediaInstanceWaitEvents` (in `memory.atomic.wait`) wakes without
any message and without JSPI: mechanism 1 of siblings §7. A guest that waits in
`wguiInstanceWaitEvents` is woken through the embedder bridge
`MediaCtxBuilder::event_waker` into `GuiCtx::event_waker()` and gets
`WGUIWaitReasons_Woken` (siblings §3c); both are Rust in the same shared
memory, so W_m can call it.

**Audio data.** W_m copies each `AudioData` into a PCM pool in SDK memory
(`copyTo` is synchronous, webcodecs §4), closes the `AudioData` at once, and
the handle names the pool slot. `wmediaAudioDataCopyTo` in W_g is then a plain
copy.

**Frame to texture (the one place that needs an event-loop turn).**
`wgpuWasixQueueCopyExternalImageToTexture` runs in the worker that owns the
device. Its resolver looks for the frame in a local map; if absent it posts a
claim to W_m, the guest suspends (JSPI), W_m answers with `frame.clone()`
transferred over the port (transfer moves the reference, not pixels:
webcodecs §3.5), the host calls `copyExternalImageToTexture` and closes its
clone. After the first claim from a given device worker for a given decoder,
W_m **prefetches**: it posts a clone of each new output to that worker at
output time, so the clone is usually delivered during a suspension the guest
makes anyway (its previous `wgpuSurfacePresent` suspends until the next
animation frame, siblings §3b) and the copy finds it locally [I: the
prefetch]. A prefetched clone of a frame the guest has closed is closed at the
device worker's next turn; until then it pins one decoder buffer.

This also covers Nauta's experimental shared GPU owner (device in a separate
worker): the resolver runs wherever the webgpu host that owns the device runs,
and W_m posts there (siblings Open question 7).

**Pixels (`RequestPixels`).** W_m awaits `frame.copyTo(staging)` into SDK
memory and queues `RequestCompleted`; `CopyTo` in W_g copies staging to guest
memory. Two CPU copies, no JSPI. It is the slow path by design.

**Audio output.** `media_page.js` creates one `AudioContext` and one worklet
node per output. `Write` in W_g copies guest memory to the ring in SDK memory:
one copy, no message (output-sync §5.3). The worklet reads 128 frames per
`process()`, writes silence and counts when short, and publishes
`(framesConsumed, currentFrame)`. The page publishes `getOutputTimestamp()` and
`outputLatency` into the same block a few times a second, since only the page
can read them, converting `performanceTime` with both `performance.timeOrigin`
values (output-sync §5.3). `GetPosition` reads the block under a seqlock and
combines the two. The page thread takes no lock (it may not block,
siblings §3a).

### 8.4 Is JSPI required?

| Use | JSPI |
|---|---|
| Decode, records, wait, support, audio decode, audio output, `CopyTo` | **no** |
| `wgpuWasixQueueCopyExternalImageToTexture` | yes, but wasmer-webgpu in a browser already refuses to run without it (`SDK/js/src/index.ts:917-927` via siblings §3b) |
| Suspending `wmediaInstanceWaitEvents` (so the guest worker's own event loop turns while it waits) | optional, the embedder's choice, as in gui |

A browser without JSPI therefore still gets sound and decoded pixels through
`CopyTo`; it gets no WebGPU at all from the sibling, which is not a media
limit.

### 8.5 Browsers lacking pieces

| Browser | What is missing (source) | What the host reports | What the guest does |
|---|---|---|---|
| Safari 16.4 to 18.x | `AudioDecoder` (webcodecs §6.1) | feature `AudioDecoder` absent; audio queries answer `None` | decodes audio with its own software decoder, plays through `AudioOutput` (Web Audio is present) |
| Safari, AV1 | hardware only (webcodecs §6.2) | `None` or `Hardware`, per probe | picks another codec |
| Chrome, HEVC | platform decoders only (webcodecs §6.2) | per probe | same |
| Firefox desktop | no `copyExternalImageToTexture(VideoFrame)` (webcodecs §5.4) | the copy import still works through its internal readback (6.5 item 8); `SupportFlags_ExternalImage` is clear, so the guest knows it is not a GPU path | uses it, or prefers a smaller stream |
| Firefox for Android | no WebCodecs (webcodecs §6.1) | features `VideoDecoder` and `AudioDecoder` absent | own software decoders, own upload path; `AudioOutput` still works |
| Any, hidden tab | codec reclaimed after 10 s idle (webcodecs §1.9) | `DecoderInterrupted {Reclaimed}` | re-feeds from a key chunk when it resumes |
| Any, before a gesture | `AudioContext` suspended (output-sync §5.1) | state `Blocked` | section 7.4 |
| Safari, every version | the `format` option of `VideoFrame.copyTo` (webcodecs §3.3) | feature `VideoFrameCopyToRGBA` absent | reads back in the frame's own format and converts itself, or uses the GPU path |

Every row is a queried answer, never an instantiation failure, which is what is
left of this repository's old "no new imports" rule (nauta-consumer §5.1).

---

## 9. Native host architecture

### 9.1 Shape

```
 guest thread(s) ──imports──► MediaHost (per scope: tables, limits, policy, event queue, waker)
                                  │ per decoder: bounded command queue
                                  ▼
                              decoder thread (one per decoder)        platform callback threads
                                validate + convert framing              VideoToolbox output callback
                                submit to the platform decoder ───────► MF work queue / VA sync
                                                                              │ retained picture
                                  reorder queue (pts order, depth from SPS) ◄─┘
                                  budget check ──► record ──► lock-free queue ──► waker
 audio:  guest Write ──copy──► SPSC ring ──► device callback thread (CoreAudio / WASAPI / PipeWire)
                                              drains, inserts silence, stores (frames, host time)
```

- Imports never block: they copy, enqueue and return. The decoder thread is the
  only thread that waits on the platform. The audio callback takes no lock a
  guest can hold (output-sync §5.4).
- The producer side of the event queue is lock-free and only signals the waker,
  as in gui (`GUI/src/host/wait.rs:1-11` via siblings §3a); the same loom model
  is reused for the wait path.
- `MediaCtx::builder()` with `.policy()`, `.limits()`, `.event_waker()`,
  `.backend()`; `ctx.scope()`, `ctx.runtime_hooks()`, `ctx.usage()`,
  `ctx.runtime_control().terminate_all()`; with feature `webgpu`,
  `ctx.external_images()` returns the provider of section 6.5. Closing a scope
  destroys decoders, releases platform sessions and silences audio at once
  (siblings Implication 16). Every import runs inside an autorelease pool on
  Apple (`WGPU/src/native/mod.rs:28-41` via siblings §5).
- Process model in v0: in the embedder's process. The ABI hands out only
  handles and copies, so a helper process can be added later without a guest
  change (linux §6.4; prior-art Implication 19).

### 9.2 Backends, in the order they are built

| Order | Host | Video decode | Audio decode | Audio output | Where the untrusted bitstream is parsed |
|---|---|---|---|---|---|
| 0 | every OS | **headless test backend** (9.3) | same | manual-clock sink | host, Rust |
| 1 | macOS | `VTDecompressionSession`, asynchronous flag, host reorder queue, `DoNotOutputFrame` for pre-roll; `VTRegisterSupplementalVideoDecoderIfAvailable('vp09')` once at start (apple §2.2-2.4, Implication 10) | `AudioConverter` with the description as magic cookie; Opus pre-skip applied by the host (apple §4) | a default-output audio unit that follows the system default device (apple §7); host resampler when rates differ | config records in the host (Rust, bounds-checked); slice data in Apple's sandboxed decoder service for most decoders (apple §9) |
| 2 | Windows | decoder MFTs driven by hand for H.264 (hardware and in-box software) on a per-decoder MTA thread; direct DXVA for VP9/AV1/HEVC is a later internal step and must not leak into the ABI (windows Implication 12) | AAC MFT | WASAPI shared mode, event driven, `IAudioClock` + QPC for the position pair (windows §7) | Microsoft's or the vendor's parser, in the host process (windows §9) |
| 3 | Linux | VA-API through Rust parsers (`cros-codecs` as the starting point), `libva` loaded at run time; then Vulkan Video; then V4L2; NVDEC not at all (linux §8 item 11) | none from the OS: host software by policy, or the guest's | cpal (PipeWire, PulseAudio, ALSA) (linux §2.2) | the host's Rust parsers, then the driver |

Stated per platform, because it differs:

- Before any platform decoder sees a chunk, the host validates what it can in
  Rust: description records, parameter sets, dimensions against
  `MediaLimits::max_coded_size`, and the key flag. This is option G of
  linux §6.3: not a sandbox, but it rejects malformed headers and absurd sizes
  and is the parser Linux needs anyway.
- The host owns one shared converter between WebCodecs framing and each
  backend's (length-prefixed to Annex B for the H.264 MFT, parsed structures
  for VA-API): the guest never learns which a backend wants (prior-art §14
  mistake 11).
- A decoder is created on the adapter the embedder's WebGPU uses, wired by the
  embedder (`MediaCtxBuilder::gpu_adapter_hint`); explicit per-decoder pairing
  is the reserved `TargetDevice` chain (windows Implication 11; linux §8
  item 8). [I: that embedder wiring is enough for single-GPU machines.]

### 9.3 The headless and test backend

The default backend when no other is enabled, and the reference for record
ordering, as `HeadlessSystem` is for gui (linux §7.4; siblings Implication 18).

- **Fake codecs** `wmedia-test-video` and `wmedia-test-audio`. A chunk is a
  32-byte header `{u32 magic; u32 width; u32 height; u32 flags; u32
  reorderIndex; u32 seed; u32 inject; u32 reserved}`; the frame is a pattern
  computed from the seed in I420 or NV12, so its hash is the same on every
  host. `reorderIndex` exercises the reorder queue; `inject` forces
  `DataError`, `SessionLost`, a dropped chunk, a slow decode, or a failure.
- **Manual-clock audio sink**: consumes the ring against a clock the test
  script advances; can be told to underrun, to change device, to start
  `Blocked`.
- **Scriptable support table**: "hardware H.264 only", "everything Pending
  until asked", "none".
- The same programs run on the native host and, with a JS implementation of
  the fake codecs in W_m, in Chrome (siblings §4 "the same binaries run on
  both hosts").

Conformance programs (each with an expected transcript): `decode_order`,
`reconfigure`, `drain_reset_epochs`, `wouldblock_invariant`, `frame_budget`,
`interrupted`, `decode_only`, `copy_to`, `audio_clock`, `audio_underrun`,
`audio_blocked`, `support_pending`, plus the house set `newer.c`, `misuse.c`,
`threads.c`, `killed.c`, `budget.c`, `abi_sweep`, `link_all`, `abi_check`. The
coverage gate fails if any of the 43 functions is used by no program.

---

## 10. Software codecs, licensing and policy

### 10.1 Where software decoders live

| Placement | v0 | Reason |
|---|---|---|
| OS software decoder reached through the OS API (Apple's software H.264, the in-box H.264 MFT) | **yes**, class `Software` | no codec code in our binary; the licence burden is the OS vendor's (linux §5.5) |
| Guest, compiled to Wasm (Nauta's FFmpeg H.264 + AAC) | **stays**, outside the ABI | measured: 1080p H.264 at 135 fps on one thread (nauta-consumer §1.3); it is the last fallback on every host and runs inside the sandbox. Its frames enter the renderer as plain planes; they are not `WMEDIAVideoFrame`s (prior-art Implication 22) |
| Host-native royalty-free software (rav1d/dav1d, libopus, Symphonia) | cargo features `sw-av1`, `sw-opus`, `sw-audio`, **off by default** | needed for VP9/AV1 on Macs without hardware and for Opus on Windows/Linux, but each is native code parsing untrusted input in the host process (linux §6.3 options D, E). Stance A ships the smallest default and lets the distributor opt in |
| Host-native royalty-bearing software (FFmpeg, OpenH264) | features `sw-ffmpeg`, `sw-openh264`, loaded at run time, never default | H.264, HEVC and AAC still carry pool licences in 2026 (linux §0 item 5, §8 item 14) |
| Host-loaded Wasm codec modules | **reserved**: the host-side feature name `wasm-codecs` and the class `Software` already describe them; no ABI change is needed to add them | the sandboxed home for software codecs (linux §8 item 15); real, but not needed to play H.264 + AAC with sound |

### 10.2 What the default host ships

`default = []` plus, per target, the OS backend and the headless backend. No
codec source code. On a machine with no OS decoder for a codec the support
answer is `None` and the guest uses its own decoder or tells the site it cannot
play that type. Sites pick streams from these answers (nauta-consumer §5.7), so
honesty here is a feature: a host that would decode AV1 slowly in software
should say `None` or `Software` without `Smooth`, not `Hardware`.

Legal review is still open for the questions in linux §9 item 8 (does calling
an OS decoder need a pool licence; AAC-LC status). Nothing in v0's default
build depends on the answers, which is one reason for this default.

### 10.3 Embedder policy and limits

```rust
pub struct MediaPolicy {
    pub hardware_decoders: bool,      // OS / GPU decoders                         default true
    pub os_software_decoders: bool,   // OS-provided software decoders             default true
    pub native_software: bool,        // host-linked software (cargo features)     default false
    pub audio_output: bool,           //                                           default true
    pub frame_readback: bool,         // CopyTo / RequestPixels                    default true
    pub external_images: bool,        // frames may be named to wasmer-webgpu      default true
    // reserved, all default false: encoders, audio_input, video_capture, display_capture, protected_content
}

pub struct MediaLimits {
    pub max_instances: u32,               // 4
    pub max_decoders: u32,                // 16
    pub max_hardware_sessions: u32,       // 8   over it: DecoderConfigured.status = LimitExceeded
    pub max_audio_outputs: u32,           // 8
    pub max_open_frames_per_decoder: u32, // 16  upper clamp for maxOpenFrames
    pub max_frame_bytes: u64,             // 512 MiB of decoded pictures per scope
    pub max_gpu_pinned_frames: u32,       // 8   section 6.4
    pub max_coded_size: (u32, u32),       // 8192 x 8192
    pub max_chunk_bytes: u32,             // 8 MiB
    pub max_queued_chunk_bytes: u64,      // 16 MiB per decoder
    pub max_pending_requests: u32,        // 256
    pub max_audio_ring_ms: u32,           // 2000
    pub max_audio_data_bytes: u64,        // 16 MiB of decoded PCM per scope
}
```

- A feature is listed only when the host can and the policy allows; a denied
  call answers `Denied`; a limit answers `LimitExceeded`; `ctx.usage()` reports
  live totals (siblings §5).
- An embedder that runs untrusted guests sets `hardware_decoders = false`,
  `os_software_decoders = false` and gets a host that offers audio output and
  nothing that parses a bitstream: today's `BIB_MEDIA_HARDWARE=0` and
  `BIB_MEDIA_CODECS=software` switches, as policy (nauta-consumer §5.7).
- JS SDK options are plain data: `media: { permissions: {...}, limits: {...} }`
  (siblings Implication 15). Cargo features: `wasix`, `js`, `cli`, `webgpu`,
  `videotoolbox`, `mediafoundation`, `vaapi`, `audio-cpal`, and the `sw-*`
  set (linux §7.3).

---

## 11. DRM/EME and a host-composited video layer

**Position: neither is in v0, both are reserved, and v0 does not pretend to
cover them.**

- WebCodecs cannot carry DRM and in a browser the only route to a CDM is a
  media element fed by MSE (webcodecs §7.2; mse-eme §3.1). Natively,
  hardware-secure paths never give frames to the application (mse-eme §4.3;
  windows §8). So DRM needs a host-owned renderer that takes *encoded* samples
  and presents into an opaque layer: a second object family, not an extension
  of a decoder (output-sync §4; mse-eme §4.4).
- The same layer is the lowest-power path for clear content (an overlay plane,
  no guest GPU pass) and the only one independent of the guest's threads
  (windows §6.4; output-sync §4).
- YouTube watch and Shorts, TikTok, Twitch, X, Instagram and Vimeo need no EME
  for their ordinary catalogue; Netflix-class services are unusable without it
  (mse-eme §4.5). The bar set for this project is in the first group.
- Clear Key needs nothing from the host: the guest decrypts and uses the
  ordinary path (mse-eme §4.4 "Practical limits").

What is reserved so that the second tier is purely additive (see also 2.2):

| Slot | Purpose |
|---|---|
| `WMEDIAChunk.nextInChain` + sType `ChunkEncryption = 0x0003` (scheme, key id, IV, subsample map, crypt/skip pattern) and `WMEDIAChunkFlags_Protected` | the renderer's `Enqueue` takes the same `WMEDIAChunk`, so no call changes when encryption arrives (mse-eme Implication 9) |
| `WMEDIAPixelFormat_Opaque`, frame flags `Readable` / `Importable` already optional, flag `Protected = 0x40` | the frame API never assumes a frame is readable (output-sync Implication 14) |
| Handle types `WMEDIARenderer`, `WMEDIAVideoLayer`, `WMEDIATimebase`, `WMEDIAKeySystem`, `WMEDIAKeySession`; features 0x27-0x2B; event types 0x50-0x6F | the object family: tracks, enqueue, rate, seek, current time, a layer bound to a `WGUIWindow` rectangle, EME-shaped sessions moving opaque blobs |
| Feature `ByteStreamAppend = 0x2B` | browser-host DRM only (mse-eme §6.2 step 3) |

What stance A gives up by waiting: Netflix-class sites; system HDR tone
mapping; PiP and AirPlay; overlay-plane power; video that keeps pace when
every guest thread is busy. None is needed for the stated bar, and the layer
needs a z-order contract among three projects that nobody has designed
(windows Open question 3; mse-eme Open question 5).

---

## 12. Nauta integration

### 12.1 Deleted, replaced, kept

| Today | With wasmer-media v0 |
|---|---|
| `tools/wasix/browser-page/native-media.rs` (the `/bib-media/h264` device) | deleted; the native host replaces it |
| `src/native/media/HardwareVideoDecoder.{h,cpp}` | deleted |
| `src/napi/bindings/MediaSourceBindings.cpp:241-549` (WebCodecs through NAPI in the engine worker) | deleted; the JS host replaces it |
| `src/embedder/BibMediaCodec.cpp:31-55,156-237` (plane pool, `wgpuQueueWriteTexture` uploads) | replaced by the copy import into a small pool of RGBA textures; the old path remains only for guest-decoded FFmpeg frames |
| `src/native/media/MediaDecoder` + FFmpeg (H.264, AAC) in the guest | kept as the fallback when support is `None` or a decoder fails |
| `web/media-pcm-sink.js` (Emscripten-era `AudioBufferSourceNode` scheduling) | deleted; `AudioOutput` replaces it |
| `BibSourceBuffer`, `BibMSEPlayer`, `FragmentedMP4`, `ProgressiveMP4`, display-refresh pacing | **kept** (nauta-consumer Implications, closing list) |

### 12.2 Which seam binds to which function

The codec seam is nine functions (`src/embedder/BibMediaCodec.h:11-26`):

| Seam | Binds to |
|---|---|
| `codecAvailable(audio)`, `maximumAVCLevel()`, and the hardcoded type table at `BibMediaSource.cpp:76-97,637-649` | `wmediaInstanceRequestSupport` once at engine start for the table of types, then `wmediaInstanceGetSupport` synchronously inside `supportsTypeAndCodecs`; re-asked on `SupportChanged` |
| `configureCodec`, `reconfigureCodec` | `wmedia*DecoderConfigure` (the second is the ordered reconfigure of 5.3) |
| `codecReady(id)`, callback `mediaSourceCodecEvent(id, failed, ready)` | `DecoderConfigured`, `DecoderFailed` records |
| `decodeSample(id, bytes, pts, duration, sync, display)` | `wmedia*DecoderDecode` with `Key` = sync, `DecodeOnly` = not display, cookie = the sample's index |
| `SourceBufferPrivate::isReadyForMoreSamples` / `notifyClientWhenReadyForMoreSamples` | "last `Decode` was not `WouldBlock`" / `DecoderProgress` with `InputReady` |
| `SourceBufferPrivate::flush` (seek) | `wmedia*DecoderReset`: no more destroy-and-reopen |
| `drainCodec(id)`, `allSamplesInTrackEnqueued` | `wmedia*DecoderDrain(tag)` |
| `presentCodec(id, seconds, playing)` | guest-side pick from its queue of frame handles (7.5), then `wgpuWasixQueueCopyExternalImageToTexture`, then wrap the texture as the `NativeImage` the retained renderer draws |
| `refreshGPUFrame(id)` | copy the frame handle still held into a texture of the new device |
| `mediaSourceCodecGPUFrame` / `mediaSourceCodecFrame` (RGBA bytes) | `VideoFrameOutput` record; RGBA bytes only on the readback path (`wmediaVideoFrameCopyTo`), for canvas `drawImage` and `getImageData` |
| `mediaSourceCodecDropped` | `ChunkDropped`, plus the guest's own count of frames it skipped |
| `mediaSourceCodecAudio` (PCM) | `AudioDataOutput`, `wmediaAudioDataCopyTo`, `wmediaAudioOutputWrite` |
| `BibMSEPlayer` wall clock (`BibMediaSource.cpp:519-536`) | audio master from `wmediaAudioOutputGetPosition` while the output is `Running`; the existing clock otherwise |
| `setVolumeDouble`, `setMuted` | `wmediaAudioOutputSetVolume` |
| `play()` autoplay decision | `WMEDIAAudioOutputInfo.flags & GestureRequired`, state `Blocked` |
| engine idle wait | unchanged: `wguiInstanceWaitEvents`, woken by the media waker, then `wmediaInstancePollEvents` |
| decoder-thread `Notify` with a generation counter (`BibMediaCodec.cpp:74-85`) | the record's `epoch` |

Out of v0's reach and unchanged: Web Audio (`AudioDestination` wants a pull
callback, nauta-consumer §2.1 row 10; it can be built as a guest thread that
renders ahead into `AudioOutput`, at a latency cost [I]), page-facing WebCodecs
encoders, capture, EME.

### 12.3 Copies of each decoded frame, before and after

| Host | Before (source) | After, v0 |
|---|---|---|
| In-tab, Chrome | 3 CPU copies of RGBA (browser buffer, Wasm memory, `SkData`) plus an upload, behind a promise chain; about 10% dropped at 480p60 (nauta-consumer §1.4) | 0 CPU copies, 1 GPU blit, 1 `VideoFrame` transfer |
| macOS, hardware | 2 CPU copies (`pread` into the guest heap, `wgpuQueueWriteTexture` into staging) plus the staging-to-texture copy; Graphite converts on sampling (nauta-consumer §1.2) | stage 1: 1 CPU copy (host, IOSurface to staging) + 1 blit. Stage 2: 0 CPU copies + 1 blit |
| Any host, guest FFmpeg | 1 CPU copy per frame (three R8 planes) (nauta-consumer §1.3) | unchanged |
| Windows, Linux | no hardware path exists | section 6.6 |

Compressed input natively goes from five copies per sample (nauta-consumer
§1.2) to three: parser to `EncodedSample`, guest to host inside `Decode`, host
to the platform's block buffer [I].

Host calls per displayed frame: one `Decode`, a share of one `PollEvents`, one
copy import, one `Close`: four, constant, against a budget where host-call
transitions were 8% of YouTube's boot work (nauta-consumer §5.2).

Guest memory: decoded pictures leave wasm32 entirely, so the 32 MiB plane
budget and the level 4.2 cap go away (nauta-consumer §5.7).

---

## 13. Milestones, with fail-fast gates

The 60-second YouTube cutoff is an attestation problem, not a media one
(nauta-consumer §1.5). Every YouTube criterion below is therefore measured over
seconds 10 to 55 of a watch page, and repeated on a local MSE page that serves
the same itag 299 (H.264 1080p60) and itag 140 (AAC) files for a full 5
minutes. Reference machine: the Apple M-series laptop of the existing
measurements. All thresholds are my targets [I]; the baselines they are set
against are cited.

**G0. Spike: the browser frame hop (1 week, no ABI).** The riskiest
assumption: decoding in a separate worker and moving each `VideoFrame` to the
device's worker costs nothing that matters. Built with the existing in-tab
plumbing, as the plan already describes
(`docs/plans/youtube-playback.md:150-155`).
- Exit: local MSE page, 1080p60 H.264, in-tab Chrome stable: at most 0.5% of
  frames dropped over 5 minutes (baseline about 10% at 480p60); transfer plus
  copy at most 2 ms at p95 per frame; total CPU of all Chrome processes at most
  1.3 times Chrome playing the same file in a `<video>`. Repeated at 2160p30.
- Also proves: an SDK worker that runs no guest can own WebCodecs objects and
  wake a guest blocked in `Atomics.wait`.
- **Kill / change course:** over 2% dropped or p95 over 6 ms means section 8
  changes to "decoders live in the device-owning worker" before any spec is
  written.

**G1. Spike: the browser audio clock (1 week, no ABI).** Second riskiest: a
position assembled from worklet counters and a page-published
`getOutputTimestamp` is good enough to be the master clock.
- Exit: a flash-and-beep test clip shows mean A/V offset within 20 ms and
  standard deviation at most 5 ms on wired output, and within 40 ms after
  switching to a Bluetooth output; no underrun in 5 minutes while the feeding
  guest thread is stalled 250 ms every 2 s (500 ms ring); `Blocked` to
  `Running` on the first click.
- **Kill / change course:** jitter above 15 ms means timestamps must be taken
  in the worklet, and `Estimated` becomes the normal case to design for.

**M1. Spec, codegen, headless host, conformance.** `spec/media.json`, the
generated header and Rust traits, the headless backend, the programs of 9.3.
- Exit: 43 of 43 functions covered; `abi_sweep` never panics; transcripts
  identical on the native headless host and in Chrome; loom model of the wait
  path passes; `newer.c` built against a header with one invented function
  instantiates and gets `Unimplemented`.

**M2. macOS native host, with sound.** VideoToolbox, AudioToolbox, CoreAudio,
the copy import at stage 1 in wasmer-webgpu's wgpu host.
- Exit: Nauta native, YouTube 1080p60 + AAC: 0 dropped frames in steady state
  (today's number, nauta-consumer §1.2), A/V offset within 40 ms, process CPU
  at most 22% of a core (today 21-22% without sound). Sleep/wake: playback
  resumes within 1 s of re-feeding from a key chunk. Seek: no new platform
  session is created.
- **Kill:** CPU above 26% means the stage-1 blit costs more than the upload it
  replaces; go straight to M4 before integrating further.

**M3. Browser host.** The media worker, page half, worklet, resolver wiring in
the JS SDK.
- Exit: in-tab Chrome, YouTube watch page 1080p60 H.264 + AAC, seconds 10 to
  55: at most 1% of frames dropped by `getVideoPlaybackQuality()`, sound within
  40 ms of picture; the same on the local page for 5 minutes. Safari 26: plays
  with sound. Firefox desktop: plays through the readback fallback at 720p30
  with at most 2% dropped.

**M4. macOS stage 2 (IOSurface planes, no CPU copy).**
- Exit: the wgpu chain of apple §6.2 runs end to end; a 10-minute test-pattern
  playback shows no recycled-surface artefact (frame hashes); process CPU at
  most 19% of a core on the M2 clip (21.5% minus the roughly 3% plane upload,
  nauta-consumer §1.2).
- **Kill:** if `create_texture_from_hal` textures fail wgpu-core validation or
  cannot be made safe, stage 2 moves to the Dawn host and the wgpu host stays
  at stage 1.

**M5. Nauta cut-over.** Old stack deleted (12.1); frames picked on the
compositor thread.
- Exit: YouTube boot, first 12 s: at most 30 dropped frames (today 197-248,
  Chrome 8: nauta-consumer §5.3). One guest binary instantiates on both hosts
  and on a host with every media feature denied.

**M6. Windows** (MFT H.264 + AAC, WASAPI). Exit: the M2 criteria on a Windows
11 machine with an integrated GPU, with CPU at most 1.5 times Chrome's on the
same page.

**M7. Linux** (VA-API H.264/VP9/AV1, cpal). Exit: the M2 criteria on Intel
graphics with CPU at most 1.5 times Chrome's.

**Freeze gate.** `wasmer_media_v0` is declared grow-only only after two real
consumers run unchanged against it: Nauta, and one non-browser consumer (an
SDL3 audio driver over `AudioOutput` plus a cutscene player, or an ffplay-style
port), as gui was held open until SDL3 and winit ran (siblings §8 item 2).

---

## 14. Risks and open questions

### 14.1 The burden of proof, stated plainly

**Smoothness.** What supports "a guest-driven pipeline is browser-class":

- It is how browsers work inside. The sync policy lives with the consumer of
  the clock, not in the codec, in Chromium and Media3 (prior-art §13 shapes 10,
  13); WebKit on Apple silicon decodes MSE video with `VTDecompressionSession`
  itself (apple §5.2).
- It is measured here: with a guest-driven pipeline over a far worse transport
  (a file device and two CPU copies per frame), this repository plays 1080p60
  with zero drops in steady state (nauta-consumer §1.2).
- The drops that remain come from long main-thread tasks (nauta-consumer §5.3).
  v0 removes the host half of that cause: decoding does not depend on any guest
  event loop (section 8), handles and records work from any guest thread, and
  the audio ring covers 500 ms of guest silence.

What does **not** follow from the ABI: the guest must itself pick and present
frames off its main thread. That is guest work (milestone M5), and until it is
done a busy main thread still drops frames. A host-presented tier would remove
the dependency altogether; it is reserved, not built.

**Power.** Not proven, and I do not claim parity. Today: 21-22% of a core
against Chrome's 14.6% on the same page (nauta-consumer §1.2). v0 removes the
plane upload (about 3%); the rest is the guest's compositing, presentation and
clock, which no codec ABI changes. A guest-driven pipeline cannot use an
overlay plane, and it pays one GPU pass per shown frame. My expectation is
within about 1.3 times Chrome [I]. Matching it needs the reserved layer tier.

### 14.2 Risks

| # | Risk | Consequence | Experiment that closes it |
|---|---|---|---|
| 1 | Per-frame `VideoFrame` transfer plus a JSPI suspension is slow, or the transferred frame is no longer GPU-backed (webcodecs Open question 2) | browser path misses 60 fps | G0 |
| 2 | An SDK worker that runs no guest cannot be started with the shared module, or cannot call the Rust waker | section 8 falls back to JS-only records and JSPI | G0, first day |
| 3 | The browser audio position is too noisy (prior-art Open question 5) | audible or visible sync drift | G1 |
| 4 | `reset()` + `configure()` in browsers re-creates the hardware decoder slowly | seeks are slow in the tab | time 100 seeks in G0's harness; if over 50 ms each, emulate `Reset` by letting outputs of the old epoch run out and closing them |
| 5 | The wgpu IOSurface chain does not validate, or colour is wrong (apple Open question 4; a Firefox colour bug is cited there) | macOS stays at one CPU copy per frame | M4, with a colour-bar hash test |
| 6 | The native blit into RGBA costs more than today's plane upload | native CPU regresses | M2's kill criterion |
| 7 | 500 ms of audio ring is not enough under YouTube's boot | gaps at start | log the longest gap between `Write` calls during M3; raise the default or move the audio feed to its own guest thread |
| 8 | Duplicate timestamps break `DecodeOnly` and cookie matching in the browser host (5.4) | a wrong frame shown after a seek on unusual streams | a conformance stream with duplicated timestamps, run against Chrome, Safari and Firefox |
| 9 | Admission control (4.3) is wrong somewhere and the queue can overflow after all | lost handles | a property test in the headless host that drives every producer at its limit with a guest that never polls |
| 10 | The strict import rule of wasmer-webgpu (2.4 item 3) surprises third-party guests | a guest built for webgpu 0.2 does not start on a 0.1 host | accepted; documented in both READMEs. Revisit only if wasmer-webgpu changes its policy |
| 11 | In-process platform decoders are an attack surface on Windows and Linux (linux §6.3 option B) | a decoder bug is a host compromise | not closed in v0: mitigated by Rust validation, limits and policy; the helper process is the later hardening step |
| 12 | Windows: D3D11 decode to D3D12 sharing without fences in wgpu-hal (windows Open question 5) | Windows stays on CPU planes | a two-day spike before M6: flush + event query on D3D11, then sample on D3D12, on Intel, AMD and NVIDIA |

### 14.3 Open questions I could not close

| # | Question | Why it matters | How to close it |
|---|---|---|---|
| 1 | Is JSPI available in Safari in late 2026? (siblings Open question 2) | decides whether Safari gets the WebGPU path at all; media itself does not need it | check the shipping Safari and run wasmer-webgpu's browser tests there |
| 2 | Are a worker's timers and `Atomics.wait` timeouts throttled in a hidden tab? (output-sync Open question 11) | background audio needs the feeding thread to keep running | a hidden-tab soak test in G1: count late `Write` calls over 10 minutes |
| 3 | Which platforms report `format: null` for hardware frames, and does native-format `copyTo` work there? (webcodecs Open question 3) | decides how often `Readable` is clear in a browser | a probe page over the support matrix; record `format` per codec and platform |
| 4 | How many frames can each backend let a guest hold? (prior-art Open question 7) | the guaranteed minimum of 4 and default of 8 are guesses | per backend, raise `maxOpenFrames` until the decoder stalls or memory doubles; write the numbers into the host |
| 5 | How many concurrent hardware sessions per platform? (mse-eme Open question 11; apple Open question 3) | feed pages; the default `max_hardware_sessions = 8` is a guess | open sessions until creation fails, per platform; set the default below it |
| 6 | Does YouTube serve this client VP9 or AV1 once support answers are truthful, and at which sizes? (nauta-consumer Open question 10) | decides whether `sw-av1` or a WebM demuxer becomes urgent | trace `isTypeSupported` and `decodingInfo` calls from the in-tab guest with a truthful table |
| 7 | Should the host time-stretch for `playbackRate` other than 1.0? (mse-eme Implication 6) | low-latency live players nudge the rate; without it the guest needs its own time-stretcher | measure whether a guest-side WSOLA at 48 kHz stereo costs under 1% of a core; if not, implement the reserved feature |
| 8 | Can Web Audio's 128-frame pull be served well by a guest thread writing ahead into `AudioOutput`? (nauta-consumer Open question 2) | Web Audio latency in the guest | build `AudioDestination` over `AudioOutput` with a 10 ms ring and measure round-trip latency |
| 9 | Does `optimizeForLatency` hurt B-frame streams in any backend? (nauta-consumer Open question 1) | Nauta sets it today | decode YouTube's itag 299 with and without it on each host; compare output delay and drops |
| 10 | Will the outcome of WebCodecs PR #969 change `reset()`? (webcodecs Open question 12) | none for guests (epochs hide it); it may simplify the browser host | re-read before the freeze gate |
| 11 | HDR: what does the browser copy produce for PQ/HLG, and when can wasmer-webgpu present anything but sRGB? (output-sync Open question 9) | v0 describes HDR frames but cannot show them faithfully | out of scope for v0; the frame metadata and `rgba16float` destinations are already in place |
| 12 | Legal: does a runtime that only calls OS decoders need a pool licence, and what is AAC-LC's status? (linux §9 item 8) | decides whether any `sw-*` feature may ever be a default | counsel review before any default changes |
| 13 | Does a zero-copy texture form ever pay off for Nauta in the browser, given that Graphite cannot sample `texture_external`? (output-sync §3.1) | decides whether `WasixExternalTexture` is worth building for the first consumer | measure the blit's GPU time at 2160p60 in G0; if under 1 ms, leave it reserved |
