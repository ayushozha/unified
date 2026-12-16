# wasmer-media, design C: security and portability first

Date: 2026-11-11. Panel design; nothing was built or changed outside this file.

**Citations.** Research reports are in the parent directory and are cited as
`[siblings §N]`, `[webcodecs §N]`, `[output-sync §N]`, `[linux §N]`
(`linux-android-software.md`), `[prior-art §N]`, `[nauta §N]`
(`nauta-consumer.md`), `[apple §N]`, `[windows §N]`, `[mse §N]`
(`mse-eme-sites.md`). "impl N" and "OQ N" mean that report's numbered
implication or open question. Code is cited as `path:line`; `GUI/` and `WGPU/`
are the sibling checkouts under
`$SCRATCH/refs/{gui,webgpu}`,
unprefixed paths are in this repository. **[I]** marks my own inference or a
number I chose; everything else is taken from the cited source.

---

## 1. Thesis

1. A media decoder is the one place where a Wasm runtime hands attacker bytes
   to memory-unsafe code outside the sandbox [linux §6.1]. So the ABI names
   **which class of code touches the bytes** (platform service or hardware,
   host-native software, host-loaded Wasm codec module, none), the embedder
   chooses per instance which classes and isolation levels are allowed, and
   the guest is always told the class it got.
2. All classes sit behind **one WebCodecs-shaped, handle-and-copy ABI**. The
   same core state machine runs in three deployments: guest worker and media
   worker in a browser, guest thread and codec thread natively, host and
   sandboxed helper process later. Nothing in the header changes between them.
3. **Every answer is truthful and every failure is a record.** "Unknown" is a
   legal answer; loss, reclaim, fallback and stall are ordinary events with
   stated recovery, never silent and never fatal to the handle.
4. A **deterministic headless host** (test codec, manual clock, scripted
   failures) is the reference implementation; real backends are checked
   against its transcripts.
5. In the browser, decode, events, audio and CPU read-back need **neither JSPI
   nor the guest Worker's event loop**. Only the WebGPU hand-off inherits what
   wasmer-webgpu itself already requires.

**Is WebCodecs strong enough as the model?** Yes for codec I/O, no for the
whole API. Its object model (configure, one access unit per decode, drain,
reset, close, codec strings and `description` bytes, presentation-order
output, closeable frames) maps one-to-one to every backend we must sit on
[webcodecs §8.1, apple impl 1, windows impl 1, prior-art §13 shape 1]. It
lacks nine things this design adds: bounded input with `WouldBlock`
[webcodecs §1.4], a stated frame budget and a stall signal [webcodecs §3.4],
a decode-only flag [nauta §5.7], non-fatal loss [webcodecs §1.2 point 2,
§1.9], epochs for stale output [webcodecs §1.2 point 4], a per-chunk cookie
[webcodecs §8.3 item 7], a capability answer that says class, isolation and
acceleration [webcodecs §6.2], any output (WebGPU, audio device) and any clock
[webcodecs §7.1].

**What role does MSE play?** None in the ABI. MSE bookkeeping stays in the
guest [mse §0, §2.6; linux impl 19]. MSE contributes four requirements to the
codec object: reconfigure at a key frame without teardown, decode-only
pre-roll, cheap reset, and write-ahead audio [prior-art impl 21, nauta impl
15]. A host-side byte-stream append is reserved (not built) for exactly one
case, DRM when the host is a browser [mse §6.2 step 3].

---

## 2. Layering and scope

### 2.1 Layers

```
guest (WebCore, FFmpeg player, SDL3 app)        demux, MSE buffers, A/V sync policy, frame choice
────────────────────────────────────────────    <wasmer/media.h>, import module wasmer_media_v0
media core (Rust, one crate, three builds)      handle tables, event queue, command ring, chunk arena,
                                                policy, limits, capability cache, reorder queue, budgets
backend trait (async, completion by message)    Platform | HostNative | WasmModule | Headless
────────────────────────────────────────────    process or worker boundary may sit here (section 9.4)
OS service / hardware / codec module / test codec
```

The core never hands a backend a guest pointer and never waits for a backend
inside an import (one bounded exception: `wmediaVideoFrameCopyTo`). That rule,
not any extra API, is what lets the backend move to another worker or process
[linux §6.4 "Option C should be designed for from the start"; prior-art impl
19].

### 2.2 In v0 (43 functions, section 3)

| Group | Count | Content |
|---|---|---|
| Global, instance, events, clock, capability | 12 | gui-shaped: version, features, instance, poll, wait, wake, time, support query |
| Codec (decode) | 8 | one `WMEDIACodec` handle type with a kind; configure video/audio decoder, decode, drain, reset, state |
| Codec (encode) | 7 | configure video/audio encoder, encode, read chunk, frame and audio-data constructors |
| Video frame | 5 | info, clone, close, copy to guest memory, export to WebGPU |
| Audio data | 2 | copy, close |
| Audio output | 9 | default info, create, destroy, write, write decoded block, position, play/pause, flush, volume |

36 of the 43 are the decode-and-output core that milestones M1 to M3 need.
The 7 encode functions are in the header and in the headless host from M1 and
get real backends at M5 (section 13); Nauta needs none of them today
[nauta §1.5], three of four other consumers do [nauta §4].

Not in `<wasmer/media.h>` but part of v0: three imports added to
`webgpu_wasix.h` (section 6).

### 2.3 Reserved, with the ABI slots named

Reserved names return `Unimplemented`/`Unsupported` on every v0 host. They
exist so that later work does not change a v0 struct.

| Future work | Reserved slot |
|---|---|
| Encrypted samples | `WMEDIASType_ChunkEncryption = 0x80000101` (must-understand bit set, chained on `WMEDIAChunk`); `WMEDIAFrameStorage_Opaque`; feature `KeySystems` |
| Host-composited layer, host-owned A/V renderer | handle types `WMEDIAVideoLayer`, `WMEDIARenderer`, `WMEDIATimebase`; features `VideoLayer`, `SampleRenderer`, `Timebase`; event types `0x0400`-`0x04FF` |
| EME sessions | handle types `WMEDIAKeySystem`, `WMEDIAKeySession`; event types `0x0500`-`0x05FF` |
| Browser-host DRM | feature `ByteStreamAppend` |
| Capture | handle types `WMEDIAAudioInput`, `WMEDIACaptureSource`; features `AudioInput`, `VideoCapture`; event types `0x0600`-`0x06FF` |
| Zero-copy WebGPU | `wgpuWasixDeviceImportExternalImagePlanes`, `wgpuWasixDeviceImportExternalTexture`; `WMEDIAExportPaths_Planes`, `_ExternalTexture` |
| Encode from a texture | feature `FrameFromTexture` |
| Drain that keeps references | feature `NonDestructiveDrain` |
| Guest-side parsing | feature `StatelessDecode`, codec kind value `WMEDIACodecKind_StatelessVideoDecoder = 5` |
| HDR side data | `WMEDIASType_HdrMetadata = 0x00000102`; feature `HdrMetadata` |
| Surround, device choice, time-stretch | features `AudioSurround`, `AudioDeviceSelection`, `AudioTimeStretch`; `channelMask` field already present |
| Start audio at a host time | `hostTime` argument of `wmediaAudioOutputSetPlaying`; feature `AudioStartAtTime` |
| One `poll()` for everything | feature `EventFd` (gui reserves the same name, `GUI/include/wasmer/gui.h:269`) |
| iOS backgrounding | event type `WMEDIAEventType_LifecycleChanged = 0x0105` |

### 2.4 Rejected, and why

| Rejected | Reason |
|---|---|
| Host-side MSE as the base | Duplicates portable engine code with host-specific eviction and `buffered` rounding [mse impl 1, §6.1 "Cross-host determinism: Poor"]; makes the host parse hostile containers as well as hostile elementary streams [mse §6.1 "Sandbox"]. |
| Host-owned player as the base | The two shipped examples grew escape hatches [prior-art §14 mistakes 20, 21]; it cannot give frames to a compositor [mse §3.2]. |
| Callbacks into the guest; pull audio | Forbidden by the siblings [siblings §3]; impossible on an audio thread [prior-art §15b]. |
| Native handles or host pointers in the ABI | A guest cannot hold them, browsers have none, wasmer-webgpu's Dawn host already refuses them [output-sync §3.2 C]; they would also pin the decoder to the host process. |
| Demuxers, muxers, `ImageDecoder` | Every consumer brings its own [nauta §4]; `ImageDecoder` is a demuxer and Safari ships it only in Technology Preview [webcodecs OQ 9]. |
| Royalty-bearing codecs compiled into the default host | AAC has no free tier, H.264/HEVC charge per unit shipped [linux §5.1, impl 14]. |
| GStreamer or system FFmpeg as a default backend | A second runtime with a plugin registry and LGPL linking constraints [linux §1.7]. They remain possible opt-in backends of class `HostNative`. |
| Silent hardware-to-software fallback | "Nothing is imitated" [siblings §1, impl 14]. Fallback happens only inside the class set the guest allowed and is announced (section 5.6). |
| Guessing capability answers | Sites pick formats from them [nauta §5.7, mse §5.1]. |

### 2.5 Stateless decode: evaluated, not offered to guests

The option: the guest parses the bitstream and manages the DPB; the host
receives validated picture parameters and slice data and submits them to
DXVA, VA-API, Vulkan Video or V4L2-stateless [windows impl 13, §9].

For it:
- Three of four Linux decode APIs and direct DXVA are stateless, so a host on
  those needs parsers anyway [linux §0 item 2, windows §3.3].
- A parser inside Wasm keeps header parsing in the sandbox, which no browser
  can do [windows §9].

Against it:
- It cannot be implemented on VideoToolbox, decoder MFTs, MediaCodec or
  WebCodecs, which take whole access units [prior-art §8]. A guest would need
  both paths, so it is not portable.
- The header would carry each codec's parameter-set and reference model
  (H.264, HEVC, VP9, AV1) [prior-art §14 mistake 1].
- It does not remove the main exposure: slice data still reaches the driver
  and the hardware unparsed, and validation "does not protect against bugs in
  slice decoding" [linux §6.3 option G].
- The host must validate the parameters just as carefully whether a guest or
  a host component produced them.

Decision: **not a guest ABI in v0.** The security benefit is taken another
way: the parser front-end for stateless backends is a **host-loaded Wasm
module** behind the internal codec-module interface (section 10.2, kind
"front-end"). The guest still calls `wmediaCodecDecode` with an access unit;
the module parses in its own sandbox; the host validates the normalized
parameters (bounds against the configured size, reference indices against the
DPB, slice ranges inside the chunk) and submits. The feature name and codec
kind are reserved (section 2.3) in case a consumer with its own parsers, such
as an FFmpeg hwaccel port, later justifies exposing the same seam to guests.
[I] for the whole decision; the experiment that would overturn it is OQ 9 in
section 14.

### 2.6 Burden of proof: what the stance costs

| Concern | Cost | Evidence |
|---|---|---|
| Per-frame import calls | Decode, Export, WebGPU copy, Close, plus an amortized poll: about 5 calls per frame, constant | Host-call transitions were 8% of YouTube's boot work [nauta §5.2]; 300 calls/s is far below that load [I] |
| Chunk arena copy | One `memcpy` of the compressed access unit | About 1 MB/s at 8 Mbps against 187 MB/s for one decoded 1080p60 copy [prior-art §15c] |
| Policy and header checks | Policy at configure; a parameter-set sniff per key frame | Needed anyway for reorder depth and Annex B conversion [apple §2.3, windows §3.2] |
| GPU blit instead of plane import (v0 only) | One host render pass per shown frame, zero CPU copies | Removes today's two CPU copies natively and three in-tab [nauta §1.2, §1.4]; plane upload alone is about 3% of a core at 1080p60 [output-sync §2.5]. GPU cost of a 4K blit: not measured [I: small next to decode] |
| Strictest policy (Wasm modules only) | About 2.2x CPU and a 1080p60 H.264 ceiling | 46% against 21-22% of a core measured with FFmpeg in Wasm [linux §4.2]; VP9/AV1 in Wasm unmeasured [linux OQ 6] |
| `untrusted` preset on macOS and in a browser | None: the platform decoder is already out of process, so the preset still allows it | VideoToolbox runs decoders in a sandboxed server [apple §9]; a browser decodes in its own processes [nauta §1.4] |
| `untrusted` preset on Windows and Linux before the helper process exists | No hardware decode by default; the embedder opts in | MFTs and VA-API drivers run in the host process [linux §6.3 option B] |
| Helper process (M6) | One process, IPC per chunk, "a few ms of latency"; frames still by handle | [linux §6.3 option C] |
| v0 size | 43 functions, 16 record types | wasmer-webgpu has 203 functions [siblings §4]; Nauta already imports 27 from gui [nauta §5.1] |

---

## 3. Object model and the v0 function list

### 3.1 Conventions (taken from wasmer-gui unless stated)

- Import module `wasmer_media_v0`; header `<wasmer/media.h>`; no guest
  library; `WMEDIA_IMPORT(name)` as `WGUI_IMPORT` (`GUI/include/wasmer/gui.h:28-34`).
- Every function returns `WMEDIAStatus` or `void`, except `wmediaGetVersion`
  and `wmediaHasFeature` (`stub_result: exception`, 0 is a safe answer)
  [siblings §1].
- A host that does not know an import of `wasmer_media_v0` stubs it to zero,
  so `Unimplemented = 0` [siblings §1].
- **A host with media disabled still serves the module, all stubs.** This
  differs from the siblings' "disabled means the guest fails to start"
  [siblings §5]; the reason is one guest binary for every host
  [nauta §5.1 "What remains true"].
- Handles: `uint32_t`, `(generation << 20) | (index + 1)`, 0 is null, valid on
  every guest thread, table per `MediaScope` (one command and what it spawns),
  everything destroyed with its instance and with the wasm instance
  [siblings §2].
- Structs are passed by pointer; extensible ones start with `nextInChain`;
  `WMEDIA_STYPE_MUST_UNDERSTAND = 0x80000000`; `NULL` descriptor means the
  INIT values [siblings §2].
- Media timestamps: `int64_t` microseconds; durations `uint64_t` microseconds
  (WebCodecs [webcodecs §8.1]). Host times: `uint64_t` nanoseconds on the
  clock of `wmediaInstanceGetTime`.
- All functions may be called from any thread. Calls on one object are
  applied in the order the host receives them; the relative order of
  simultaneous calls from two threads on one codec is unspecified.
- Before 1.0 a minor version may lay structs out anew, and the host refuses
  an instance built against another minor, exactly gui's rule
  (`GUI/include/wasmer/gui.h:15-16`). `wasmer_media_v0` becomes grow-only when
  Nauta and one non-browser consumer run on it unchanged [siblings §8 item 2].

Statuses common to every function and not repeated below: `Unimplemented`
(older host), `InvalidHandle` (null, stale, wrong type, or a codec of the
wrong kind), `InvalidArgument` (missing pointer, bad enum, non-zero reserved
field, invalid UTF-8), `Unsupported` (an unknown must-understand chained
struct). A pointer outside linear memory traps [siblings §2]. Imports of a
closed scope trap [siblings §5].

### 3.2 Constants, basic types, enums

```c
#define WMEDIA_IMPORT_MODULE "wasmer_media_v0"
#define WMEDIA_ABI_VERSION (0x00000001U)          /* major << 16 | minor: 0.1 */
#define WMEDIA_MAX_EVENT_SIZE (1024)              /* largest v0.1 record is 168 bytes */
#define WMEDIA_WAIT_FOREVER (UINT64_MAX)
#define WMEDIA_STRLEN (SIZE_MAX)
#define WMEDIA_STYPE_MUST_UNDERSTAND (0x80000000U)

typedef uint32_t WMEDIABool;
typedef uint32_t WMEDIAInstance;
typedef uint32_t WMEDIACodec;        /* a decoder or an encoder; see WMEDIACodecKind */
typedef uint32_t WMEDIAVideoFrame;   /* one reference to a decoded or constructed picture */
typedef uint32_t WMEDIAAudioData;    /* one block of PCM held by the host */
typedef uint32_t WMEDIAAudioOutput;

typedef struct WMEDIAStringView { const char* data; size_t length; } WMEDIAStringView;
typedef struct WMEDIAChainedStruct { struct WMEDIAChainedStruct* next; uint32_t sType; } WMEDIAChainedStruct;

typedef enum WMEDIAStatus {
    WMEDIAStatus_Unimplemented   = 0x00,   /* 0x00-0x0D: identical to WGUIStatus */
    WMEDIAStatus_Success         = 0x01,
    WMEDIAStatus_Error           = 0x02,
    WMEDIAStatus_Unsupported     = 0x03,
    WMEDIAStatus_InvalidArgument = 0x04,
    WMEDIAStatus_InvalidHandle   = 0x05,
    WMEDIAStatus_BufferTooSmall  = 0x06,   /* the size needed was written; nothing else was */
    WMEDIAStatus_Pending         = 0x07,   /* the answer needs a request first */
    WMEDIAStatus_Denied          = 0x08,   /* the embedder's policy, the user or the platform said no */
    WMEDIAStatus_LimitExceeded   = 0x09,
    WMEDIAStatus_NotFound        = 0x0A,
    WMEDIAStatus_Busy            = 0x0B,
    WMEDIAStatus_Lost            = 0x0C,   /* the object's host side is gone */
    WMEDIAStatus_Cancelled       = 0x0D,
    WMEDIAStatus_WouldBlock      = 0x0E,   /* bounded input is full; a record will say when to retry */
    WMEDIAStatus_KeyRequired     = 0x0F,   /* a key chunk is required here */
    WMEDIAStatus_InvalidState    = 0x10,   /* e.g. decode on an unconfigured codec */
    WMEDIAStatus_Force32 = 0x7FFFFFFF
} WMEDIAStatus;

typedef enum WMEDIAFeatureName {
    WMEDIAFeatureName_VideoDecode      = 0x01,  /* some video decoder class is allowed and present */
    WMEDIAFeatureName_AudioDecode      = 0x02,
    WMEDIAFeatureName_VideoEncode      = 0x03,
    WMEDIAFeatureName_AudioEncode      = 0x04,
    WMEDIAFeatureName_AudioOutput      = 0x05,
    WMEDIAFeatureName_FrameReadback    = 0x06,  /* wmediaVideoFrameCopyTo in the frame's own format */
    WMEDIAFeatureName_FrameConvertRGBA = 0x07,  /* CopyTo may convert to RGBA/BGRA */
    WMEDIAFeatureName_FrameExport      = 0x08,  /* wmediaVideoFrameExport: a wasmer-webgpu host is wired */
    WMEDIAFeatureName_AudioOutputS16   = 0x09,
    WMEDIAFeatureName_WasmCodecModules = 0x0A,  /* class WasmModule can be served here */
    WMEDIAFeatureName_ManualClock      = 0x0B,  /* headless host driven by a script */
    /* Reserved (section 2.3): */
    WMEDIAFeatureName_NonDestructiveDrain = 0x20, WMEDIAFeatureName_StatelessDecode = 0x21,
    WMEDIAFeatureName_AudioSurround = 0x22, WMEDIAFeatureName_AudioDeviceSelection = 0x23,
    WMEDIAFeatureName_AudioTimeStretch = 0x24, WMEDIAFeatureName_AudioStartAtTime = 0x25,
    WMEDIAFeatureName_AudioInput = 0x26, WMEDIAFeatureName_VideoCapture = 0x27,
    WMEDIAFeatureName_Timebase = 0x28, WMEDIAFeatureName_VideoLayer = 0x29,
    WMEDIAFeatureName_SampleRenderer = 0x2A, WMEDIAFeatureName_KeySystems = 0x2B,
    WMEDIAFeatureName_ByteStreamAppend = 0x2C, WMEDIAFeatureName_HdrMetadata = 0x2D,
    WMEDIAFeatureName_EventFd = 0x2E, WMEDIAFeatureName_FrameFromTexture = 0x2F,
    WMEDIAFeatureName_Force32 = 0x7FFFFFFF
} WMEDIAFeatureName;

typedef enum WMEDIACodecKind {
    WMEDIACodecKind_VideoDecoder = 1, WMEDIACodecKind_AudioDecoder = 2,
    WMEDIACodecKind_VideoEncoder = 3, WMEDIACodecKind_AudioEncoder = 4,
    /* 5 reserved: StatelessVideoDecoder */
    WMEDIACodecKind_Force32 = 0x7FFFFFFF
} WMEDIACodecKind;

/* Which code touches the guest's bytes. A set in policy and config, one bit in answers. */
typedef uint32_t WMEDIACodecClass;
static const WMEDIACodecClass WMEDIACodecClass_None       = 0x0;
static const WMEDIACodecClass WMEDIACodecClass_Platform   = 0x1; /* OS media service, driver, hardware, or the hosting browser */
static const WMEDIACodecClass WMEDIACodecClass_HostNative = 0x2; /* software linked into or loaded by the host as native code */
static const WMEDIACodecClass WMEDIACodecClass_WasmModule = 0x4; /* software running as a Wasm instance the host loaded */

typedef enum WMEDIAIsolation {      /* where the class's parser runs relative to the runtime process */
    WMEDIAIsolation_Unknown = 0,
    WMEDIAIsolation_Sandboxed = 1,           /* a Wasm instance */
    WMEDIAIsolation_OutOfProcess = 2,        /* another OS process (decoder service, browser process, helper) */
    WMEDIAIsolation_InProcessMemorySafe = 3, /* host process, memory-safe language, no assembly */
    WMEDIAIsolation_InProcess = 4,           /* host process, native code or a vendor driver */
    WMEDIAIsolation_Force32 = 0x7FFFFFFF
} WMEDIAIsolation;

typedef enum WMEDIAAcceleration { WMEDIAAcceleration_Unknown = 0, WMEDIAAcceleration_Hardware = 1,
    WMEDIAAcceleration_Software = 2, WMEDIAAcceleration_Force32 = 0x7FFFFFFF } WMEDIAAcceleration;
typedef enum WMEDIATriState { WMEDIATriState_Unknown = 0, WMEDIATriState_No = 1, WMEDIATriState_Yes = 2,
    WMEDIATriState_Force32 = 0x7FFFFFFF } WMEDIATriState;

typedef enum WMEDIAClassPreference {
    WMEDIAClassPreference_Default = 0,         /* Platform, then WasmModule, then HostNative, among the allowed */
    WMEDIAClassPreference_PreferHardware = 1,  /* refuse a Platform decoder known to be software when another class exists */
    WMEDIAClassPreference_PreferSoftware = 2,
    WMEDIAClassPreference_PreferIsolated = 3,  /* order by WMEDIAIsolation value, lowest first */
    WMEDIAClassPreference_Force32 = 0x7FFFFFFF
} WMEDIAClassPreference;

typedef enum WMEDIAUnsupportedReason {
    WMEDIAUnsupportedReason_None = 0,
    WMEDIAUnsupportedReason_NoBackend = 1,        /* no allowed class has this codec */
    WMEDIAUnsupportedReason_Policy = 2,           /* a class has it; the embedder does not allow that class or codec */
    WMEDIAUnsupportedReason_ComponentMissing = 3, /* the OS lacks an installable part (codec pack, media feature pack) */
    WMEDIAUnsupportedReason_Profile = 4,          /* codec known; profile, level, size, depth or rate is not */
    WMEDIAUnsupportedReason_Limit = 5,            /* an embedder limit (size, sessions) */
    WMEDIAUnsupportedReason_Busy = 6,             /* resources are in use now */
    WMEDIAUnsupportedReason_Force32 = 0x7FFFFFFF
} WMEDIAUnsupportedReason;

typedef enum WMEDIAPixelFormat {
    WMEDIAPixelFormat_Unknown = 0,      /* storage is Opaque, or the host cannot name the layout */
    WMEDIAPixelFormat_I420 = 1, WMEDIAPixelFormat_I420P10 = 2, WMEDIAPixelFormat_I420P12 = 3,
    WMEDIAPixelFormat_I420A = 4, WMEDIAPixelFormat_I422 = 5, WMEDIAPixelFormat_I422P10 = 6,
    WMEDIAPixelFormat_I444 = 7, WMEDIAPixelFormat_I444P10 = 8,
    WMEDIAPixelFormat_NV12 = 9,
    WMEDIAPixelFormat_P010 = 10,        /* not in WebCodecs [webcodecs §3.2]; what 10-bit hardware returns [apple §2.5, windows §3.3] */
    WMEDIAPixelFormat_NV12A = 11,       /* 'v0a8' [apple §2.5] */
    WMEDIAPixelFormat_RGBA = 12, WMEDIAPixelFormat_RGBX = 13, WMEDIAPixelFormat_BGRA = 14, WMEDIAPixelFormat_BGRX = 15,
    WMEDIAPixelFormat_Force32 = 0x7FFFFFFF
} WMEDIAPixelFormat;
/* High-bit-depth samples are 16-bit little-endian; P010 carries the value in the high bits. */

typedef enum WMEDIAFrameStorage { WMEDIAFrameStorage_Cpu = 1, WMEDIAFrameStorage_Gpu = 2,
    WMEDIAFrameStorage_Opaque = 3 /* reserved: never produced in v0 */, WMEDIAFrameStorage_Force32 = 0x7FFFFFFF } WMEDIAFrameStorage;

/* ITU-T H.273 code points, as WebCodecs VideoColorSpace uses [apple impl 9]. 2 is H.273's "unspecified". */
typedef struct WMEDIAColorSpace { uint8_t primaries; uint8_t transfer; uint8_t matrix;
    uint8_t range; /* 0 unspecified, 1 limited, 2 full */ } WMEDIAColorSpace;

typedef enum WMEDIASampleFormat { WMEDIASampleFormat_F32 = 1 /* interleaved */, WMEDIASampleFormat_F32Planar = 2,
    WMEDIASampleFormat_S16 = 3, WMEDIASampleFormat_S16Planar = 4, WMEDIASampleFormat_Force32 = 0x7FFFFFFF } WMEDIASampleFormat;

/* 128-bit capabilities exchanged with wasmer-webgpu (section 6). Same bytes as the WGPUWasix* types. */
typedef struct WMEDIAExternalImage { uint64_t id[2]; } WMEDIAExternalImage;
typedef struct WMEDIAExternalImageTarget { uint64_t id[2]; } WMEDIAExternalImageTarget;  /* all zero: none */

typedef uint32_t WMEDIAExportPaths;   /* what the WebGPU host will be able to do with an exported frame */
static const WMEDIAExportPaths WMEDIAExportPaths_CopyGpu = 0x1;  /* copy to texture, no CPU copy of pixels */
static const WMEDIAExportPaths WMEDIAExportPaths_CopyCpu = 0x2;  /* copy to texture through a CPU upload */
static const WMEDIAExportPaths WMEDIAExportPaths_Planes = 0x4;   /* reserved: plane textures */
static const WMEDIAExportPaths WMEDIAExportPaths_ExternalTexture = 0x8; /* reserved */
```

### 3.3 Global and instance

```c
typedef struct WMEDIAInstanceDescriptor {
    WMEDIAChainedStruct* nextInChain;
    uint32_t abiVersion;                       /* leave as WMEDIA_INSTANCE_DESCRIPTOR_INIT sets it */
    size_t requiredFeatureCount;
    const WMEDIAFeatureName* requiredFeatures;
    WMEDIAStringView label;
} WMEDIAInstanceDescriptor;

typedef enum WMEDIAHostKind { WMEDIAHostKind_Native = 1, WMEDIAHostKind_Browser = 2, WMEDIAHostKind_Headless = 3,
    WMEDIAHostKind_Force32 = 0x7FFFFFFF } WMEDIAHostKind;

typedef struct WMEDIAInstanceInfo {
    WMEDIAHostKind hostKind;
    WMEDIACodecClass decoderClasses;   /* what policy allows AND the host has */
    WMEDIACodecClass encoderClasses;
    uint32_t isolationMask;            /* bit (1 << WMEDIAIsolation) for each level policy allows */
    uint32_t capabilityGeneration;     /* see WMEDIACapabilitiesChangedEvent */
    uint32_t maxChunkBytes;            /* largest access unit wmediaCodecDecode accepts */
    uint32_t maxCodecs;
    uint32_t maxSupportQueries;        /* per wmediaInstanceQuerySupport call */
    uint32_t flags;                    /* 1 = clock is the WASI monotonic clock; 2 = records also wake wguiInstanceWaitEvents */
    uint32_t reserved;
} WMEDIAInstanceInfo;

/* Blocks: never. Returns 0 on a host without the function. */
uint32_t wmediaGetVersion(void);
/* Blocks: never. The host can do it AND the embedder allows it. */
WMEDIABool wmediaHasFeature(WMEDIAFeatureName feature);
/* Blocks: never. Writes up to capacity, always sets count. */
WMEDIAStatus wmediaGetFeatures(size_t capacity, WMEDIAFeatureName* features, size_t* count);
/* Blocks: never. Fails: Unsupported (another ABI version, or a required feature is missing),
   Denied (policy allows no media at all), LimitExceeded (instances). */
WMEDIAStatus wmediaCreateInstance(const WMEDIAInstanceDescriptor* descriptor, WMEDIAInstance* instance);

/* Destroys every codec, frame, audio data block and audio output created on it. Pending requests
   complete as Cancelled and are dropped with the queue. Blocks: never; hardware sessions are
   released by the host afterwards. */
void wmediaInstanceDestroy(WMEDIAInstance instance);
WMEDIAStatus wmediaInstanceGetInfo(WMEDIAInstance instance, WMEDIAInstanceInfo* info);          /* never blocks */

/* As wguiInstancePollEvents: whole records, oldest first; buffer 8-byte aligned and at least
   WMEDIA_MAX_EVENT_SIZE. Never blocks. Copying a record out is what "delivers" the frame or
   audio data it carries (section 5.4). Signals reach the program here ("signals": true). */
WMEDIAStatus wmediaInstancePollEvents(WMEDIAInstance instance, void* buffer, size_t capacity, size_t* written);
/* May block, up to timeout ns. reasons: 1 Events, 2 Woken, 4 Interrupted, 0 timeout
   (WGUIWaitReasons values). A guest with a window waits in wguiInstanceWaitEvents instead; the
   embedder wires the two so that a media record ends that wait as Woken (section 8.3). */
WMEDIAStatus wmediaInstanceWaitEvents(WMEDIAInstance instance, uint64_t timeout, uint32_t* reasons);
WMEDIAStatus wmediaInstanceWake(WMEDIAInstance instance);                                         /* never blocks */
/* The clock of every host time in this API. Hosts make it the clock of wguiInstanceGetTime.
   Never blocks. */
WMEDIAStatus wmediaInstanceGetTime(WMEDIAInstance instance, uint64_t* time);
```

### 3.4 Capability query

```c
typedef struct WMEDIASupportQuery {
    WMEDIAChainedStruct* nextInChain;
    WMEDIACodecKind kind;
    WMEDIAStringView codec;                  /* WebCodecs registry string: "avc1.64002a", "vp09.00.40.08", "mp4a.40.2", "opus" */
    const void* description; size_t descriptionSize;   /* optional; lets the host check the exact parameter sets */
    uint32_t width, height;                  /* coded size; 0 = any */
    uint32_t framerateMilli;                 /* frames per 1000 seconds; 0 = unknown */
    uint32_t bitrate;                        /* bits per second; 0 = unknown */
    uint32_t sampleRate, channelCount;       /* audio */
    WMEDIAColorSpace colorSpace;
    WMEDIACodecClass allowedClasses;         /* 0 = every class the policy allows */
    WMEDIAClassPreference preference;
    WMEDIAExternalImageTarget outputTarget;  /* the WebGPU device frames will go to, or zero */
} WMEDIASupportQuery;

typedef struct WMEDIASupportAnswer {         /* fixed width; also embedded in a record. 48 bytes */
    uint32_t supported;        /* WMEDIABool */
    uint32_t reason;           /* WMEDIAUnsupportedReason */
    uint32_t codecClass;       /* the one class that would serve it now */
    uint32_t isolation;        /* WMEDIAIsolation of that class */
    uint32_t acceleration;     /* WMEDIAAcceleration; Unknown in a browser unless it says */
    uint32_t smooth;           /* WMEDIATriState: can keep up at the given size and rate */
    uint32_t powerEfficient;   /* WMEDIATriState */
    uint32_t exportPaths;      /* WMEDIAExportPaths frames would offer to outputTarget */
    uint32_t maxOpenFrames;    /* frame budget a codec would get; 0 = unknown */
    uint32_t maxInstances;     /* concurrent codecs of this kind the host expects to sustain; 0 = unknown */
    uint32_t generation;       /* capability generation the answer belongs to */
    uint32_t reserved;
} WMEDIASupportAnswer;

/* Request. Completes as `count` WMEDIASupportAnswerEvent records (index 0..count-1) followed by one
   RequestCompleted{tag, kind = QuerySupport}. Blocks: never.
   Fails: LimitExceeded (count > maxSupportQueries, or too many requests pending). */
WMEDIAStatus wmediaInstanceQuerySupport(WMEDIAInstance instance, size_t count, const WMEDIASupportQuery* queries, uint64_t tag);
/* Synchronous view of the host's answer cache. Blocks: never.
   Fails: Pending (not known yet: issue wmediaInstanceQuerySupport first). */
WMEDIAStatus wmediaInstanceGetSupport(WMEDIAInstance instance, const WMEDIASupportQuery* query, WMEDIASupportAnswer* answer);
```

Why both: WebCore's `supportsTypeAndCodecs` is synchronous [nauta §2.1 row 1]
while a browser answers `isConfigSupported` with a promise [webcodecs §1.2].
`Pending` is gui's convention for "a synchronous getter that needs a request
first" [siblings §3a]. The headless host and the native hosts answer
`GetSupport` directly for every codec whose probe is cheap [I].

Truth rules (normative):

1. An answer describes the backend `Configure` would choose **now, under the
   current policy**, and names its class.
2. `Unknown` is never upgraded. A browser host reports `acceleration =
   Unknown` because WebCodecs does not say [webcodecs §6.2]; `powerEfficient`
   comes from Media Capabilities where available [I].
3. A class the policy forbids is invisible except as `reason = Policy`.
4. If `Configure` fails for a non-transient reason after a `supported`
   answer, the host bumps the capability generation, queues
   `CapabilitiesChanged`, and answers unsupported for that signature from then
   on. Configuration can still fail; that is stated, not hidden
   [prior-art §13 shape 9].
5. A host never answers `supported` on the strength of a class outside
   `allowedClasses`.

### 3.5 Codecs: decode

```c
typedef struct WMEDIACodecDescriptor {
    WMEDIAChainedStruct* nextInChain;
    WMEDIACodecKind kind;
    WMEDIAStringView label;
} WMEDIACodecDescriptor;

typedef uint32_t WMEDIADecoderFlags;
static const WMEDIADecoderFlags WMEDIADecoderFlags_OptimizeForLatency = 0x1;  /* minimise reorder delay [webcodecs §2.1] */
static const WMEDIADecoderFlags WMEDIADecoderFlags_PreferPowerSaving  = 0x2;  /* e.g. VT 1x real-time mode [apple §2.2] */

typedef struct WMEDIAVideoDecoderConfig {
    WMEDIAChainedStruct* nextInChain;
    WMEDIAStringView codec;
    const void* description; size_t descriptionSize;  /* avcC / hvcC bytes; NULL: Annex B, parameter sets in band [webcodecs §2.6] */
    uint32_t codedWidth, codedHeight;        /* 0 = not declared. When declared, an upper bound the host enforces */
    uint32_t displayAspectWidth, displayAspectHeight;  /* 0 = from the stream */
    WMEDIAColorSpace colorSpace;             /* overrides in-band values member by member; 2 = keep in-band */
    uint32_t rotation;                       /* 0, 90, 180, 270 degrees clockwise; copied to frames */
    WMEDIABool flip;
    WMEDIACodecClass allowedClasses;         /* 0 = every class the policy allows */
    WMEDIAClassPreference preference;
    WMEDIADecoderFlags flags;
    uint32_t minOpenFrames;                  /* frames the guest wants to hold at once; 0 = host default */
    WMEDIAExternalImageTarget outputTarget;  /* the WebGPU device frames will be exported to, or zero */
} WMEDIAVideoDecoderConfig;

typedef struct WMEDIAAudioDecoderConfig {
    WMEDIAChainedStruct* nextInChain;
    WMEDIAStringView codec;
    const void* description; size_t descriptionSize;  /* AudioSpecificConfig, OpusHead, fLaC+STREAMINFO, Vorbis headers */
    uint32_t sampleRate, channelCount;       /* as WebCodecs: ignored or overridden where the registry says so [webcodecs §2.3] */
    WMEDIACodecClass allowedClasses;
    WMEDIAClassPreference preference;
    WMEDIADecoderFlags flags;
    uint32_t reserved;
} WMEDIAAudioDecoderConfig;

typedef uint32_t WMEDIAChunkFlags;
static const WMEDIAChunkFlags WMEDIAChunkFlags_Key        = 0x1;
static const WMEDIAChunkFlags WMEDIAChunkFlags_DecodeOnly = 0x2;   /* decode, keep as reference, produce no output */

typedef struct WMEDIAChunk {               /* one access unit / frame / packet, never a partial one. 40 bytes on wasm32 */
    WMEDIAChainedStruct* nextInChain;      /* reserved: WMEDIASType_ChunkEncryption */
    const void* data;
    size_t size;
    WMEDIAChunkFlags flags;
    int64_t timestamp;                     /* presentation time, microseconds */
    uint64_t duration;                     /* microseconds; 0 = unknown */
    uint64_t cookie;                       /* returned with the frame or the drop record */
} WMEDIAChunk;

typedef enum WMEDIACodecStateValue { WMEDIACodecStateValue_Unconfigured = 1, WMEDIACodecStateValue_Configured = 2,
    WMEDIACodecStateValue_Force32 = 0x7FFFFFFF } WMEDIACodecStateValue;

typedef struct WMEDIACodecState {          /* 40 bytes */
    uint32_t state;           /* WMEDIACodecStateValue */
    uint32_t kind;
    uint32_t epoch;           /* bumped by Reset, CodecLost and CodecError */
    uint32_t configSerial;    /* of the newest accepted Configure */
    uint32_t pendingChunks;   /* accepted, not yet handed to the backend */
    uint32_t pendingBytes;
    uint32_t openFrames;      /* backings outstanding against the budget (section 5.4) */
    uint32_t maxOpenFrames;
    uint32_t flags;           /* 1 KeyRequired, 2 Stalled, 4 Draining, 8 ConfigurePending */
    uint32_t codecClass;      /* class serving it now; 0 while unconfigured or pending */
} WMEDIACodecState;

/* Blocks: never. The codec starts Unconfigured. Fails: Denied (policy forbids this kind),
   LimitExceeded (codecs). No backend is created yet. */
WMEDIAStatus wmediaInstanceCreateCodec(WMEDIAInstance instance, const WMEDIACodecDescriptor* descriptor, WMEDIACodec* codec);
/* Reset, then release. Frames and audio data already delivered stay valid until closed. Never blocks. */
void wmediaCodecDestroy(WMEDIACodec codec);

/* Ordered control message. Blocks: never. On a configured codec it first drains the old
   configuration (all its outputs are still delivered), then switches (section 5.3).
   Sets state = Configured and KeyRequired at once; the outcome arrives as CodecConfigured or
   CodecError{Unsupported|Denied|Limit}. configSerial (may be NULL) identifies this configuration
   in later records.
   Fails synchronously: InvalidArgument (malformed codec string or description),
   Denied (policy allows none of allowedClasses), LimitExceeded (declared size over the limit). */
WMEDIAStatus wmediaCodecConfigureVideoDecoder(WMEDIACodec codec, const WMEDIAVideoDecoderConfig* config, uint32_t* configSerial);
WMEDIAStatus wmediaCodecConfigureAudioDecoder(WMEDIACodec codec, const WMEDIAAudioDecoderConfig* config, uint32_t* configSerial);

/* Copies the chunk out of guest memory and returns. Blocks: never.
   Fails: WouldBlock (pendingChunks or pendingBytes at its maximum: wait for CodecWritable),
   KeyRequired (a non-key chunk where a key chunk is required), InvalidState (Unconfigured),
   LimitExceeded (size > maxChunkBytes), InvalidArgument (size 0, unknown flag).
   pendingChunks may be NULL. */
WMEDIAStatus wmediaCodecDecode(WMEDIACodec codec, const WMEDIAChunk* chunk, uint32_t* pendingChunks);

/* Request, ordered after the chunks already accepted. Every pending output is delivered, then
   one RequestCompleted{tag, kind = Drain}. Afterwards a key chunk is required. Blocks: never.
   Fails: InvalidState (Unconfigured), LimitExceeded (requests pending). */
WMEDIAStatus wmediaCodecDrain(WMEDIACodec codec, uint64_t tag);
/* Immediate, not ordered. Discards accepted input and undelivered output, completes pending
   drains as Cancelled, bumps the epoch, keeps the configuration, requires a key chunk.
   Blocks: never. Legal in every state. epoch may be NULL. */
WMEDIAStatus wmediaCodecReset(WMEDIACodec codec, uint32_t* epoch);
WMEDIAStatus wmediaCodecGetState(WMEDIACodec codec, WMEDIACodecState* state);     /* never blocks */
```

Deviation from "typed handles" in the converged points: the four WebCodecs
codecs share one handle type with a `kind`. Their state machine is identical
[webcodecs §1.2], and one type gives 8 functions and one set of records
in place of 4 x 7. A call on the wrong kind is `InvalidHandle`.

### 3.6 Codecs: encode

```c
typedef enum WMEDIABitrateMode { WMEDIABitrateMode_Variable = 1, WMEDIABitrateMode_Constant = 2,
    WMEDIABitrateMode_Quantizer = 3, WMEDIABitrateMode_Force32 = 0x7FFFFFFF } WMEDIABitrateMode;
typedef uint32_t WMEDIAEncoderFlags;
static const WMEDIAEncoderFlags WMEDIAEncoderFlags_Realtime = 0x1;     /* latencyMode "realtime": may drop frames */
static const WMEDIAEncoderFlags WMEDIAEncoderFlags_AnnexB   = 0x2;     /* avc/hevc format "annexb"; default is description + length prefixes */
static const WMEDIAEncoderFlags WMEDIAEncoderFlags_KeepAlpha = 0x4;

typedef struct WMEDIAVideoEncoderConfig {
    WMEDIAChainedStruct* nextInChain;       /* per-codec option structs chain here later */
    WMEDIAStringView codec;                 /* profile and level are an upper bound [webcodecs §2.2] */
    uint32_t width, height;
    uint32_t displayWidth, displayHeight;   /* 0 = width, height */
    uint32_t bitrate;                       /* bits per second */
    uint32_t framerateMilli;
    WMEDIABitrateMode bitrateMode;
    WMEDIAEncoderFlags flags;
    uint32_t temporalLayers;                /* 1 = none; 2, 3 = L1T2, L1T3 */
    WMEDIACodecClass allowedClasses;
    WMEDIAClassPreference preference;
    uint32_t reserved;
} WMEDIAVideoEncoderConfig;

typedef struct WMEDIAAudioEncoderConfig {
    WMEDIAChainedStruct* nextInChain;
    WMEDIAStringView codec;
    uint32_t sampleRate, channelCount;
    uint32_t bitrate;
    WMEDIABitrateMode bitrateMode;          /* Variable or Constant */
    WMEDIAEncoderFlags flags;               /* AnnexB bit means "adts" for AAC, "ogg" for Opus */
    WMEDIACodecClass allowedClasses;
    WMEDIAClassPreference preference;
    uint32_t reserved;
} WMEDIAAudioEncoderConfig;

typedef struct WMEDIAVideoEncodeOptions {
    WMEDIAChainedStruct* nextInChain;
    WMEDIABool keyFrame;
    uint32_t quantizer;                     /* used with WMEDIABitrateMode_Quantizer; codec's own range */
    uint64_t cookie;
} WMEDIAVideoEncodeOptions;

typedef struct WMEDIAEncodedChunkInfo {     /* 40 bytes */
    int64_t timestamp;
    uint64_t duration;
    uint64_t cookie;
    uint32_t flags;                         /* 1 Key, 2 DescriptionChanged */
    uint32_t configSerial;
    uint32_t temporalLayer;
    uint32_t reserved;
} WMEDIAEncodedChunkInfo;

typedef enum WMEDIAChunkPart { WMEDIAChunkPart_Data = 1, WMEDIAChunkPart_Description = 2,
    WMEDIAChunkPart_Force32 = 0x7FFFFFFF } WMEDIAChunkPart;

typedef struct WMEDIAVideoFrameInit {
    WMEDIAChainedStruct* nextInChain;
    WMEDIAPixelFormat format;
    uint32_t codedWidth, codedHeight;
    uint32_t visibleX, visibleY, visibleWidth, visibleHeight;   /* zeros = whole coded size */
    WMEDIAColorSpace colorSpace;
    uint32_t rotation; WMEDIABool flip;
    size_t planeCount; const struct WMEDIAPlaneLayout* planes;  /* 0 = tightly packed */
    int64_t timestamp; uint64_t duration;
} WMEDIAVideoFrameInit;

typedef struct WMEDIAAudioDataInit {
    WMEDIAChainedStruct* nextInChain;
    WMEDIASampleFormat format;
    uint32_t sampleRate, channelCount, frameCount;
    int64_t timestamp;
} WMEDIAAudioDataInit;

/* Same contract as the decoder Configure calls. */
WMEDIAStatus wmediaCodecConfigureVideoEncoder(WMEDIACodec codec, const WMEDIAVideoEncoderConfig* config, uint32_t* configSerial);
WMEDIAStatus wmediaCodecConfigureAudioEncoder(WMEDIACodec codec, const WMEDIAAudioEncoderConfig* config, uint32_t* configSerial);
/* The host takes its own reference; the caller may close its handle at once [webcodecs §1.2].
   Blocks: never. Fails: WouldBlock, InvalidState, Denied (an Opaque frame). */
WMEDIAStatus wmediaCodecEncodeVideo(WMEDIACodec codec, WMEDIAVideoFrame frame, const WMEDIAVideoEncodeOptions* options);
WMEDIAStatus wmediaCodecEncodeAudio(WMEDIACodec codec, WMEDIAAudioData data);
/* Reads from the oldest encoded chunk the host holds. Description (when info.flags has
   DescriptionChanged) must be read before Data; reading Data removes the chunk. All or nothing.
   Blocks: never. Fails: NotFound (no chunk ready), BufferTooSmall (size written). */
WMEDIAStatus wmediaCodecReadChunk(WMEDIACodec codec, WMEDIAChunkPart part, void* buffer, size_t capacity,
                                  WMEDIAEncodedChunkInfo* info, size_t* size);
/* Copy pixels or PCM out of guest memory into a host object. Blocks: never.
   Fails: LimitExceeded (frames, bytes), Unsupported (format). */
WMEDIAStatus wmediaInstanceCreateVideoFrame(WMEDIAInstance instance, const WMEDIAVideoFrameInit* init,
                                            const void* data, size_t size, WMEDIAVideoFrame* frame);
WMEDIAStatus wmediaInstanceCreateAudioData(WMEDIAInstance instance, const WMEDIAAudioDataInit* init,
                                           const void* data, size_t size, WMEDIAAudioData* audioData);
```

Encoded output is pulled with `ReadChunk` because a key frame does not fit an
event record; the `ChunksReady` record is a mailbox (section 4).

### 3.7 Video frames

```c
typedef struct WMEDIAVideoFrameInfo {       /* fixed width, 120 bytes; also embedded in the output record */
    int64_t timestamp;                      /* the chunk's, passed through */
    uint64_t duration;
    uint32_t codedWidth, codedHeight;
    uint32_t visibleX, visibleY, visibleWidth, visibleHeight;
    uint32_t displayWidth, displayHeight;   /* after aspect ratio, before rotation */
    uint32_t format;                        /* WMEDIAPixelFormat */
    uint32_t storage;                       /* WMEDIAFrameStorage */
    WMEDIAColorSpace colorSpace;            /* resolved: in-band, then config override */
    uint32_t rotation;
    uint32_t flags;                         /* 1 Flip, 2 Discontinuity (first frame after a key chunk that restarts output),
                                               4 Concealed (decoded with missing references) */
    uint32_t codecClass;                    /* the class that produced it; 0 for constructed frames */
    float yuvToRgb[12];                     /* row-major 3x4: limited/full range and matrix already folded in.
                                               Identity for RGB formats. For plane and CopyTo consumers [output-sync impl 7] */
} WMEDIAVideoFrameInfo;

typedef struct WMEDIAPlaneLayout { uint32_t offset; uint32_t stride; } WMEDIAPlaneLayout;

typedef struct WMEDIAVideoFrameCopyOptions {
    WMEDIAChainedStruct* nextInChain;
    WMEDIAPixelFormat format;               /* Unknown (0) = the frame's own format. RGBA/BGRA need FrameConvertRGBA */
    uint32_t rectX, rectY, rectWidth, rectHeight;   /* zeros = the visible rectangle; must be sample-aligned */
    size_t planeCount; const WMEDIAPlaneLayout* planes;   /* 0 = tightly packed */
} WMEDIAVideoFrameCopyOptions;

WMEDIAStatus wmediaVideoFrameGetInfo(WMEDIAVideoFrame frame, WMEDIAVideoFrameInfo* info);        /* never blocks */
/* A second handle to the same backing. Counts against the instance's frame limit, not against
   the codec's budget (the backing is counted once). Never blocks. Fails: LimitExceeded. */
WMEDIAStatus wmediaVideoFrameClone(WMEDIAVideoFrame frame, WMEDIAVideoFrame* clone);
/* Drops this reference and every external image exported from this handle. The backing returns
   to its decoder when the last handle is closed AND the WebGPU host has finished with it
   (section 6.3). Never blocks. */
void wmediaVideoFrameClose(WMEDIAVideoFrame frame);
/* Copies planes into guest memory. layouts receives up to 4 entries. All or nothing.
   MAY BLOCK for the duration of one read-back (bounded: the host gives up after its copy
   timeout and returns Error). The only blocking call besides WaitEvents.
   Fails: BufferTooSmall (size written), Denied (policy forbids read-back, or storage is Opaque),
   Unsupported (conversion or rectangle), Lost (the backing's device or backend is gone). */
WMEDIAStatus wmediaVideoFrameCopyTo(WMEDIAVideoFrame frame, const WMEDIAVideoFrameCopyOptions* options,
                                    void* buffer, size_t capacity, WMEDIAPlaneLayout* layouts, size_t* size);
/* Mints an external image naming this frame for wasmer-webgpu, valid until this handle is
   closed. target names the WebGPU device (from wgpuWasixDeviceGetExternalImageTarget).
   paths says truthfully what that device's host can do with it. Never blocks.
   Fails: Denied (policy, or Opaque storage), NotFound (unknown target),
   Unsupported (no wasmer-webgpu host is wired), Lost. */
WMEDIAStatus wmediaVideoFrameExport(WMEDIAVideoFrame frame, const WMEDIAExternalImageTarget* target,
                                    WMEDIAExternalImage* image, WMEDIAExportPaths* paths);
```

`CopyTo` is a bounded blocking call and not a tagged request on purpose: an
asynchronous copy would make the host keep a guest pointer across calls, or
stage a second full-frame copy. Blocking keeps the house rule ("it never keeps
a pointer", `WGPU/docs/architecture.md:109-115` via [siblings §2]) and costs
nothing natively. In a browser the guest thread sleeps in `Atomics.wait` while
the media worker runs `VideoFrame.copyTo` straight into the guest's shared
memory, which `copyTo` accepts [webcodecs §3.3 `AllowSharedBufferSource`].

### 3.8 Audio data

```c
typedef struct WMEDIAAudioCopyOptions {
    WMEDIAChainedStruct* nextInChain;
    WMEDIASampleFormat format;       /* F32 and F32Planar always; S16 forms with AudioOutputS16 */
    uint32_t planeIndex;             /* planar formats: which channel */
    uint32_t frameOffset;
    uint32_t frameCount;             /* 0 = to the end */
} WMEDIAAudioCopyOptions;

/* Copies PCM from the host's block into guest memory. Never blocks (the PCM already lies in host
   memory the import can read; section 8.2). Fails: BufferTooSmall (size written). */
WMEDIAStatus wmediaAudioDataCopyTo(WMEDIAAudioData data, const WMEDIAAudioCopyOptions* options,
                                   void* buffer, size_t capacity, size_t* size);
void wmediaAudioDataClose(WMEDIAAudioData data);
```

Decoded audio is a handle and not bytes in a record because a block can exceed
a record and because the common path, decoder to speaker, should not pass
through guest memory at all (`wmediaAudioOutputWriteData`). The guest can
still read every sample, which WebCore needs for
`MediaElementAudioSourceNode` [nauta §2.1 row 12]. The host trims priming
samples and shifts the first timestamp as the 2026 WebCodecs draft does
[webcodecs §2.3], on every host.

### 3.9 Audio output

```c
typedef enum WMEDIAAudioOutputState {
    WMEDIAAudioOutputState_Paused = 1,
    WMEDIAAudioOutputState_Running = 2,
    WMEDIAAudioOutputState_Blocked = 3,      /* playing was requested; the platform wants a user gesture first */
    WMEDIAAudioOutputState_Interrupted = 4,  /* the platform took the device (a call, another app) */
    WMEDIAAudioOutputState_Lost = 5,         /* no device and none to move to */
    WMEDIAAudioOutputState_Force32 = 0x7FFFFFFF
} WMEDIAAudioOutputState;
typedef enum WMEDIAAudioLatencyHint { WMEDIAAudioLatencyHint_Playback = 1, WMEDIAAudioLatencyHint_Balanced = 2,
    WMEDIAAudioLatencyHint_Interactive = 3, WMEDIAAudioLatencyHint_Force32 = 0x7FFFFFFF } WMEDIAAudioLatencyHint;
typedef enum WMEDIAAudioCategory { WMEDIAAudioCategory_Media = 1, WMEDIAAudioCategory_Game = 2,
    WMEDIAAudioCategory_Communication = 3, WMEDIAAudioCategory_Force32 = 0x7FFFFFFF } WMEDIAAudioCategory;

typedef struct WMEDIAAudioOutputInfo {       /* the default output as it is now */
    uint32_t preferredSampleRate;            /* the device's rate: writing at it avoids a host resampler */
    uint32_t maxChannelCount;
    uint32_t minRingFrames, defaultRingFrames, maxRingFrames;   /* at preferredSampleRate */
    uint32_t flags;                          /* 1 NullSink (no device; time still advances), 2 GestureRequired (would start Blocked) */
} WMEDIAAudioOutputInfo;

typedef struct WMEDIAAudioOutputDescriptor {
    WMEDIAChainedStruct* nextInChain;
    WMEDIAStringView label;
    uint32_t sampleRate;                     /* 0 = preferredSampleRate. Otherwise the host resamples */
    uint32_t channelCount;                   /* 1 or 2 in v0 */
    uint32_t channelMask;                    /* 0 = default for channelCount; SMPTE-order bits, reserved for AudioSurround */
    WMEDIASampleFormat format;               /* F32; S16 with AudioOutputS16 */
    uint32_t ringFrames;                     /* 0 = default; clamped to [min, max] */
    uint32_t lowWaterFrames;                 /* AudioOutputWritable when queued frames fall below it; 0 = ringFrames / 2 */
    WMEDIAAudioLatencyHint latency;
    WMEDIAAudioCategory category;
} WMEDIAAudioOutputDescriptor;

typedef struct WMEDIAAudioPosition {         /* one consistent snapshot. 72 bytes */
    uint64_t framesWritten;                  /* frames accepted so far */
    uint64_t framesPlayed;                   /* of those, how many are at the output at hostTime */
    uint64_t hostTime;                       /* ns, clock of wmediaInstanceGetTime; may lie slightly in the future */
    uint64_t outputLatency;                  /* ns, informative: already inside the pair unless flag LatencyUnknown */
    uint64_t underrunFrames;                 /* silence inserted while Running with an empty ring */
    uint32_t underrunCount;
    uint32_t state;                          /* WMEDIAAudioOutputState */
    uint32_t sampleRate;                     /* the stream's */
    uint32_t deviceSampleRate;
    uint32_t ringFrames;
    uint32_t queuedFrames;
    uint32_t flags;                          /* 1 LatencyUnknown, 2 Resampling, 4 Estimated (snapshot older than 50 ms), 8 NullSink */
    uint32_t reserved;
} WMEDIAAudioPosition;

WMEDIAStatus wmediaInstanceGetAudioOutputInfo(WMEDIAInstance instance, WMEDIAAudioOutputInfo* info);   /* never blocks; Fails: Denied, NotFound */
/* Creates a paused stream on the default output. Never blocks. The actual parameters arrive as
   the output's first AudioOutputStateChanged record and in wmediaAudioOutputGetPosition.
   Fails: Denied (policy), LimitExceeded (outputs), Unsupported (rate, channels, format). */
WMEDIAStatus wmediaInstanceCreateAudioOutput(WMEDIAInstance instance, const WMEDIAAudioOutputDescriptor* descriptor, WMEDIAAudioOutput* output);
void wmediaAudioOutputDestroy(WMEDIAAudioOutput output);     /* silences at once; never blocks */
/* Copies up to frameCount interleaved frames into the host ring. Never blocks. accepted may be
   less than frameCount, including 0: a full ring is back-pressure, not an error. Legal in every
   state but Lost. Fails: Lost. */
WMEDIAStatus wmediaAudioOutputWrite(WMEDIAAudioOutput output, const void* frames, size_t frameCount, size_t* accepted);
/* The same, from a decoded block, host side: no pass through guest memory. Starts at
   frameOffset. The block is not closed. Fails: Unsupported (channel count differs), Lost. */
WMEDIAStatus wmediaAudioOutputWriteData(WMEDIAAudioOutput output, WMEDIAAudioData data, uint32_t frameOffset, size_t* accepted);
WMEDIAStatus wmediaAudioOutputGetPosition(WMEDIAAudioOutput output, WMEDIAAudioPosition* position);   /* never blocks */
/* playing = true asks the device to consume the ring; the state becomes Running, or Blocked.
   hostTime must be 0 (now) unless AudioStartAtTime. Never blocks. */
WMEDIAStatus wmediaAudioOutputSetPlaying(WMEDIAAudioOutput output, WMEDIABool playing, uint64_t hostTime);
/* Discards queued frames that have not reached the device (a seek). framesDropped may be NULL.
   framesWritten is reduced by the same count, so (framesPlayed, framesWritten) stay consistent. */
WMEDIAStatus wmediaAudioOutputFlush(WMEDIAAudioOutput output, uint64_t* framesDropped);
WMEDIAStatus wmediaAudioOutputSetVolume(WMEDIAAudioOutput output, float gain);   /* 0.0 to 1.0; applied by the host */
```

---

## 4. Event records

Wire rules are gui's: little-endian, 8-byte aligned, fixed-width fields, no
implicit padding, self-sized, total at most `WMEDIA_MAX_EVENT_SIZE`; unknown
or longer records are stepped over by `size` [siblings §2].

```c
typedef struct WMEDIAEventHeader {          /* 32 bytes */
    uint32_t size;
    uint32_t type;        /* WMEDIAEventType */
    uint32_t flags;       /* 1 Coalesced (a mailbox record that stands for several) */
    uint32_t object;      /* the WMEDIACodec or WMEDIAAudioOutput it is about, or 0 */
    uint64_t timestamp;   /* ns, clock of wmediaInstanceGetTime; never decreases from one record to the next */
    uint32_t epoch;       /* the object's epoch when the record was queued; 0 for instance records */
    uint32_t sequence;    /* counts the records this instance has been given */
} WMEDIAEventHeader;
```

### 4.1 Record types

| Type | Value | Size | Fields after the header | Delivery |
|---|---|---|---|---|
| `EventsLost` | 0x0101 | 48 | `u32 count; u32 reserved; u64 classes` | never in 0.1 (section 4.4) |
| `RequestCompleted` | 0x0102 | 48 | `u64 tag; u32 kind (1 Drain, 2 QuerySupport); u32 status` | exactly once per accepted request |
| `SupportAnswer` | 0x0103 | 96 | `u64 tag; u32 index; u32 reserved; WMEDIASupportAnswer answer` | queued |
| `CapabilitiesChanged` | 0x0104 | 40 | `u32 generation; u32 reason (1 Device, 2 Policy, 3 BackendFailed, 4 ModuleLoaded, 5 Platform)` | mailbox per instance |
| `CodecConfigured` | 0x0201 | 72 | `u32 configSerial; u32 codecClass; u32 isolation; u32 acceleration; u32 maxOpenFrames; u32 maxPendingChunks; u32 maxPendingBytes; u32 reorderDepth (0xFFFFFFFF unknown); u32 flags (1 NonDestructiveDrain, 2 SessionRecreated); u32 reserved` | queued |
| `CodecWritable` | 0x0202 | 40 | `u32 pendingChunks; u32 pendingBytes` | mailbox per codec; only after a `WouldBlock` |
| `VideoFrameOutput` | 0x0203 | 168 | `u32 frame; u32 configSerial; u64 cookie; WMEDIAVideoFrameInfo info` | queued, budgeted |
| `AudioDataOutput` | 0x0204 | 64 | `u32 audioData; u32 configSerial; i64 timestamp; u32 frameCount; u32 sampleRate; u32 channelCount; u32 channelMask` | queued, budgeted |
| `ChunksDropped` | 0x0205 | 64 | `u32 count; u32 reason (1 DecodeError, 2 MissingReference, 3 NotKey, 4 OverDeclaredBounds, 5 EncoderDropped); i64 firstTimestamp; i64 lastTimestamp; u64 lastCookie` | mailbox per codec and reason, counts add up |
| `CodecStalled` | 0x0206 | 40 | `u32 reason (1 FrameBudget, 2 AudioDataBudget, 3 EncodedChunksUnread); u32 open` | mailbox per codec; once per stall |
| `CodecLost` | 0x0207 | 48 | `u32 reason (1 SessionInvalidated, 2 Reclaimed, 3 BackendFailed, 4 DecodeError, 5 DeviceLost, 6 PolicyChanged); u32 chunksDiscarded; u32 flags; u32 reserved` | queued |
| `CodecError` | 0x0208 | 64 | `u32 errorClass (1 Unsupported, 2 Data, 3 Backend, 4 Limit, 5 Denied); u32 status; u32 configSerial; u32 reserved; i64 timestamp; u64 cookie` | queued |
| `ChunksReady` | 0x0209 | 40 | `u32 readyChunks; u32 readyBytes` | mailbox per encoder |
| `AudioOutputStateChanged` | 0x0301 | 64 | `u32 state; u32 reason (1 Created, 2 Requested, 3 GestureNeeded, 4 GestureReceived, 5 DeviceChanged, 6 Interrupted, 7 Resumed, 8 DeviceLost); u32 sampleRate; u32 deviceSampleRate; u64 outputLatency; u32 channelCount; u32 flags (1 Discontinuity: re-read the position)` | queued; same-state repeats coalesce |
| `AudioOutputWritable` | 0x0302 | 40 | `u32 queuedFrames; u32 freeFrames` | mailbox per output; on crossing `lowWaterFrames` downward |
| `AudioOutputUnderrun` | 0x0303 | 48 | `u32 underrunCount; u32 reserved; u64 underrunFrames` | mailbox per output; first underrun since the last one read |

Decoded pictures are handles in records, never pixels [siblings impl 3].

### 4.2 Ordering guarantees

1. Records of one object are in the order their causes happened. Records of
   different objects are in queue order (`sequence`).
2. `CodecConfigured{configSerial = n}` precedes every output of
   configuration n. All outputs of configuration n-1 precede it.
3. All outputs of a drain precede its `RequestCompleted`
   (WebCodecs delivers both in one task [webcodecs §8.3 item 1]).
4. `CodecLost` and `CodecError` precede every record of the new epoch. After
   one of them no output of the old epoch is queued.
5. Outputs of one codec within one epoch are in presentation order
   (section 5.1).
6. An audio output's first record is `AudioOutputStateChanged{reason =
   Created}`.
7. A mailbox record sits where its first unread cause happened and carries
   the newest values, as in gui [siblings §3a].

### 4.3 Epochs, serials, delivery

- **epoch** (per codec, in the header): bumped by `wmediaCodecReset`,
  `CodecLost`, `CodecError`. It answers "is this record from before the
  discontinuity?" by value, not by convention [prior-art §14 mistake 6;
  webcodecs §8.3 item 2].
- **configSerial** (per codec): returned by `Configure`, carried by outputs.
- A frame or audio block is **delivered** when `PollEvents` copies its record
  out. Until then it belongs to the host.
- `Reset` removes the codec's undelivered records from the queue and closes
  the frames and audio blocks they carried. Delivered ones stay open and are
  the guest's to close. A guest thread that polled a record just before
  another thread reset the codec recognises it by its epoch. [I]
- `RequestCompleted` is never removed; a cancelled drain completes with
  `status = Cancelled`.

### 4.4 Back-pressure and overflow

The queue cannot overflow, by construction:

| Record class | Bound |
|---|---|
| `VideoFrameOutput`, `AudioDataOutput` | the codec's budget (`maxOpenFrames`, audio block budget): the host queues none beyond it |
| `RequestCompleted`, `SupportAnswer` | `max_pending_requests` and `maxSupportQueries`; beyond them the call fails with `LimitExceeded` |
| `CodecConfigured`, `CodecLost`, `CodecError` | at most one unread of each per configuration or epoch change the guest itself caused, plus one `CodecLost` per host-caused loss, which stops the codec until the guest sends a key chunk |
| everything else | one mailbox slot per object and type |

So `EventsLost` is defined (for future high-rate classes) and a conforming
0.1 host never queues it. `max_pending_events` (default 1024) is checked
against the sum of the bounds when objects are created; creation fails with
`LimitExceeded` instead of the queue failing later. [I]

Input back-pressure: `wmediaCodecDecode` returns `WouldBlock` at
`maxPendingChunks` or `maxPendingBytes` (both in `CodecConfigured`).
The promise that replaces FFmpeg's "never `EAGAIN` on both sides"
[prior-art §15a]:

> After `WouldBlock`, a `CodecWritable`, `CodecStalled`, `CodecLost` or
> `CodecError` record for that codec arrives without any further call.
> `CodecStalled` means the next step is the guest's (close a frame, read a
> chunk); after it does, `CodecWritable` follows.

---

## 5. Semantics the guest can rely on

### 5.1 Order and reordering

- Input is decode order; a chunk has one timestamp, its presentation time
  [webcodecs §1.7].
- Output is presentation order on every host. The host reorders where the
  backend does not: VideoToolbox emits decode order [apple §2.3], stateless
  backends emit decode order [linux §1.1].
- `reorderDepth` in `CodecConfigured` says how many further chunks an output
  may wait for (from the SPS natively, as Firefox computes it [apple §2.3];
  unknown in a browser). A guest with a bounded input queue smaller than the
  depth must keep feeding; `WouldBlock` plus the promise of section 4.4 is
  what prevents the deadlock Nauta hit [nauta §5.4].
- A key chunk whose timestamp is lower than one already output is legal (a
  backward seek without `Reset` is not required to work; a new GOP with
  leading pictures is). The first frame after it carries `Discontinuity`. [I]
- `OptimizeForLatency` asks for depth 0 behaviour where the stream allows.

### 5.2 Drain and reset

| | `wmediaCodecDrain` | `wmediaCodecReset` |
|---|---|---|
| Ordered with decode | yes | no, immediate |
| Pending input | decoded | discarded |
| Pending output | delivered | undelivered records removed, their frames closed |
| Completion | `RequestCompleted{Drain}` | synchronous |
| Epoch | unchanged | bumped |
| Configuration | kept | kept |
| Next chunk | key | key |
| Cost | waits for the backend | must be cheap: a seek does it [nauta §5.7] |

The word "flush" is not used [prior-art §14 mistake 2]. A drain that meets the
frame budget completes only after the guest closes frames; `CodecStalled`
says so. `NonDestructiveDrain` (a drain that keeps references) is a reserved
capability, reported in `CodecConfigured.flags` [webcodecs §1.6].

`Reset` on a platform backend maps to the backend's discard (MFT flush, VT
`WaitForAsynchronousFrames` then drop) and keeps the session; in a browser it
is `reset()` followed by `configure()` with the retained configuration.

### 5.3 Reconfigure mid-stream

`Configure` on a configured codec is an ordered message: outputs of the old
configuration are all delivered, `CodecConfigured` for the new one follows,
the next chunk must be key. The decoder object, its handle and its epoch
survive. This is what MSE quality switches need and what Nauta already does
[nauta §5.5]. To drop the old configuration's pending frames instead, call
`Reset` first. Whether the backend reuses its session
(`VTDecompressionSessionCanAcceptFormatDescription` [apple §2.1]) is the
host's business. Frames are self-describing, so no "format changed" protocol
exists [prior-art §13 shape 7].

### 5.4 Frame budget and stall

- `maxOpenFrames` is stated in `CodecConfigured`. It is at least 2 and at
  least `minOpenFrames` when the host can grant that; a host whose pool is
  fixed copies frames out of the pool to honour the request, or grants fewer
  and says so. [I]
- A **backing** counts from the moment its output record is queued until
  every handle to it is closed and the WebGPU host has finished with it.
  Clones do not add to the count.
- At the budget the host queues no further output for that codec, stops
  feeding its backend, and queues one `CodecStalled{FrameBudget}`. Nothing is
  dropped. Closing a frame resumes it.
- This replaces three unstated behaviours: WebCodecs' silent stall
  [webcodecs §3.4], MediaCodec's device-dependent stall and FFmpeg's guessed
  pool [prior-art §14 mistakes 5, 13].

### 5.5 Decode-only pre-roll

A chunk flagged `DecodeOnly` is decoded and kept as a reference and produces
no record and no budget use. VideoToolbox has `kVTDecodeFrame_DoNotOutputFrame`
[apple §2.2]; other hosts drop the output by chunk identity. In a browser the
host keeps real timestamps but separates duplicates by 1 µs steps and maps
them back, so the timestamp-set emulation Nauta uses today no longer breaks on
duplicate timestamps [nauta §5.7]. [I] for the 1 µs scheme; see OQ 8.

### 5.6 Loss, fallback and error classes

Three outcomes, in rising severity. A guest that implements MSE re-enqueue
handles all three with one code path.

| Record | Meaning | State after | Guest action |
|---|---|---|---|
| `ChunksDropped` | Some access units produced nothing (bad data, missing reference, not a key where one was flagged, over the declared size). Decoding continues. | unchanged | count dropped frames |
| `CodecLost` | The backend's session is gone though the stream is fine: sleep/wake or GPU switch [apple §2.6], reclaim by a browser [webcodecs §1.9], backend or helper crash, a WebCodecs decoder that closed itself on a bad unit [webcodecs §1.2 point 2]. Pending work is discarded. | Configured, `KeyRequired`, new epoch | feed again from a key chunk |
| `CodecError` | This configuration cannot continue under the allowed classes. | Unconfigured, new epoch | `Configure` again, or use another decoder |

Rules:

- After `CodecLost` the host re-creates the session lazily at the next key
  chunk and queues a new `CodecConfigured` (flag `SessionRecreated`). It may
  name **another class**, if and only if that class is in the config's
  `allowedClasses` and the policy. That is the whole of hardware-to-software
  fallback: automatic inside the set the guest allowed, announced every time,
  never silent [nauta impl 12; siblings impl 14]. A guest that wants hardware
  only passes `allowedClasses = Platform` and gets `CodecError{Backend}`
  instead; it may then use its own software decoder [linux §4.3].
- 30 consecutive `ChunksDropped{DecodeError}` units become
  `CodecError{Data}` (Nauta's present threshold,
  `tools/wasix/browser-page/native-media.rs:233-234` via [nauta §1.2]). [I]
  for carrying the number over.
- A stream whose parameter sets exceed the declared `codedWidth`/`codedHeight`
  or the embedder's limits is refused before any backend sees it
  (`ChunksDropped{OverDeclaredBounds}`, then `CodecError{Limit}`)
  [linux §6.4].
- A chunk flagged `Key` that the host's sniffer shows is not one is dropped
  (`NotKey`), as WebCodecs says implementers should [webcodecs §1.2].

### 5.7 Policy changes while running

An embedder may tighten policy at run time (for example on battery, or on a
report). Affected codecs get `CodecLost{PolicyChanged}`, the capability
generation is bumped, and re-creation follows the rules above.

### 5.8 Kill

Closing the `MediaScope` destroys codecs, releases hardware sessions and
silences audio without the guest's cooperation; waits sleep in slices and
check the kill flag; `terminate_all()` is sticky [siblings §5, impl 16].

---

## 6. Frame to WebGPU

### 6.1 The contract

Neither header includes the other and neither host reads the other's handle
table. They exchange two 128-bit unguessable values through the guest, as the
surface selector does today (`GUI/include/wasmer/gui.h:2467-2476`,
`WGPU/include/webgpu/webgpu_wasix.h:20-37`) [siblings §6].

| Value | Minted by | Passed to | Lifetime |
|---|---|---|---|
| `WGPUWasixExternalImageTarget` | wasmer-webgpu, per device | wasmer-media (`outputTarget` in config and query, `target` in Export) | the device |
| `WMEDIAExternalImage` = `WGPUWasixExternalImage` | wasmer-media, per `wmediaVideoFrameExport` call | wasmer-webgpu | until that frame handle is closed |

Additions to `webgpu_wasix.h` (v0):

```c
typedef struct WGPUWasixExternalImageTarget { uint64_t id[2]; } WGPUWasixExternalImageTarget;
typedef struct WGPUWasixExternalImage { uint64_t id[2]; } WGPUWasixExternalImage;

typedef struct WGPUWasixExternalImageCapabilities {
    WGPUBool copy;             /* wgpuWasixQueueCopyExternalImageToTexture works on this device */
    WGPUBool planes;           /* reserved, false in v0 */
    WGPUBool externalTexture;  /* reserved, false in v0 */
    WGPUBool highBitDepth;     /* copy accepts 10-bit sources into rgba16float / rgb10a2unorm */
} WGPUWasixExternalImageCapabilities;

typedef enum WGPUWasixColorSpace { WGPUWasixColorSpace_SRGB = 1, WGPUWasixColorSpace_DisplayP3 = 2,
    WGPUWasixColorSpace_Force32 = 0x7FFFFFFF } WGPUWasixColorSpace;

typedef struct WGPUWasixCopyExternalImageSourceInfo {
    WGPUChainedStruct* nextInChain;
    WGPUWasixExternalImage image;
    WGPUOrigin2D origin;       /* in the oriented, display-sized image */
    WGPUBool flipY;
} WGPUWasixCopyExternalImageSourceInfo;

typedef struct WGPUWasixCopyExternalImageDestInfo {
    WGPUChainedStruct* nextInChain;
    WGPUTexture texture;       /* 2D, single-sampled, CopyDst | RenderAttachment; rgba8unorm, bgra8unorm,
                                  rgba16float or rgb10a2unorm */
    uint32_t mipLevel;
    WGPUOrigin3D origin;
    WGPUWasixColorSpace colorSpace;
    WGPUBool premultipliedAlpha;
} WGPUWasixCopyExternalImageDestInfo;

/* Names this device to a host that produces external images. Never blocks. */
WGPUStatus wgpuWasixDeviceGetExternalImageTarget(WGPUDevice device, WGPUWasixExternalImageTarget* target);
/* Never blocks. */
WGPUStatus wgpuWasixDeviceGetExternalImageCapabilities(WGPUDevice device, WGPUWasixExternalImageCapabilities* capabilities);
/* A queue operation, ordered like wgpuQueueWriteTexture. Converts to RGB in the destination's
   colour space and applies visible rectangle, aspect ratio, rotation and flip, as
   GPUQueue.copyExternalImageToTexture does for a VideoFrame (source size = display size
   [webcodecs §5.2]). The image is captured at the call: the frame may be closed right after.
   Natively: never blocks. In a browser: a suspending import, and it suspends only while the
   named frame has not yet reached the device's worker (section 8.4).
   Fails (WGPUStatus_Error, plus a validation error on the device): unknown or closed image,
   wrong destination usage or format, image exported to another target. */
WGPUStatus wgpuWasixQueueCopyExternalImageToTexture(WGPUQueue queue,
    const WGPUWasixCopyExternalImageSourceInfo* source,
    const WGPUWasixCopyExternalImageDestInfo* destination, const WGPUExtent3D* copySize);

/* Reserved for M5, declared so the names are fixed:
WGPUStatus wgpuWasixDeviceImportExternalImagePlanes(WGPUDevice, WGPUWasixExternalImage, WGPUWasixImportedPlanes* out);
WGPUExternalTexture wgpuWasixDeviceImportExternalTexture(WGPUDevice, const WGPUWasixExternalTextureDescriptor*); */
```

Guest sequence for one shown frame:

```
record VideoFrameOutput{frame}                       (poll)
wmediaVideoFrameExport(frame, &target, &image, &paths)   as soon as the frame is queued for display
... at the redraw the frame is chosen for ...
wgpuWasixQueueCopyExternalImageToTexture(queue, {image}, {texture}, &size)
wmediaVideoFrameClose(frame)                         any time after the copy call returned
```

### 6.2 The Rust side, in wasmer-webgpu

Mirrors `SurfaceProvider` (`WGPU/src/surface.rs:13-21`) [siblings impl 9]. The
dependency direction is wasmer-media to wasmer-webgpu, behind an optional
`webgpu` cargo feature, as gui does.

```rust
// wasmer-webgpu, public
pub trait ExternalImageProvider: Send + Sync + 'static {
    /// Resolve an id minted by another host library. `target` is the device asking.
    fn open(&self, id: [u64; 2], target: [u64; 2]) -> Option<Arc<dyn ExternalImage>>;
}
pub trait ExternalImage: Send + Sync {
    fn desc(&self) -> ExternalImageDesc;         // coded/visible/display size, rotation, flip, format,
                                                 // H.273 colour, yuv_to_rgb [f32; 12]
    fn backing(&self) -> ExternalImageBacking<'_>;
}
pub enum ExternalImageBacking<'a> {              // only handles that also cross a process boundary
    IoSurface(IoSurfaceRef),                                          // apple
    DxgiSharedHandle { handle: HANDLE, adapter_luid: i64, array_size_one: bool },   // windows
    DmaBuf { planes: &'a [DmaBufPlane], drm_format: u32, modifier: u64 },           // linux
    CpuPlanes(&'a [CpuPlane<'a>]),                                    // everywhere: bytes + stride
}
pub struct ExternalImageTargetInfo { pub backend: Backend, pub adapter: AdapterId /* registry id, LUID, DRM node */ }
impl WebGpuCtxBuilder { pub fn external_image_provider(self, p: Arc<dyn ExternalImageProvider>) -> Self; }
impl WebGpuCtx { pub fn external_image_target(&self, id: [u64; 2]) -> Option<ExternalImageTargetInfo>; }
```

### 6.3 Lifetime until GPU completion

- `open` returns an `Arc`. wasmer-webgpu holds it from the copy call until the
  submission that contains the blit has completed (`on_submitted_work_done`
  on wgpu, the `EndAccess` fence on Dawn) [output-sync §2.2 "Lifetime"].
- Dropping the last `Arc` is the release hook. wasmer-media returns the
  surface to its decoder pool only then. Apple documents the hazard this
  closes: a released pixel buffer's IOSurface is recycled while Metal still
  reads it [apple §6.1].
- `wmediaVideoFrameClose` therefore never waits for the GPU and never
  invalidates GPU work already issued. The backing stays on the codec's
  budget until the `Arc` drops (section 5.4).
- The backing variants are exactly the handles a helper process can send
  (IOSurface Mach port, DXGI NT handle, dmabuf fd) [linux §6.3 option C], so
  an out-of-process decoder changes nothing here.

### 6.4 Changes required in wasmer-webgpu

1. `spec/abi.json`: the three imports of 6.1, `wgpuWasixQueueCopyExternalImageToTexture`
   flagged `"suspending": true` (as `wasmer_wgpu_wait` is, `WGPU/spec/abi.json:89`);
   ABI minor bump. Because wasmer-webgpu refuses a module with an unknown
   import [siblings §1], a guest that imports these does not instantiate on an
   older wasmer-webgpu host. The lenient growth of `wasmer_media_v0` does not
   extend across this seam; the pair must be released together.
2. Public Rust API of 6.2: `ExternalImageProvider`, `ExternalImage`, the
   builder method, the target lookup. Today no public API reaches a texture
   behind a guest handle (`WGPU/src/lib.rs:26-52` via [siblings §6]).
3. wgpu host: a per-device blit pipeline (two-plane and three-plane YUV and
   RGBA sources, 8- and 10-bit, rotation/flip, sRGB and Display P3 output);
   plane textures made with `create_texture_from_hal` from the backing
   (`MTLDevice.makeTexture(descriptor:iosurface:plane:)` on Metal
   [output-sync §2.2]; `OpenSharedHandle` on DX12 [output-sync §2.3]); a CPU
   upload path for `CpuPlanes` that reuses the staging buffers of
   `WGPU/src/host/upload.rs`; retention of the `Arc` until
   `on_submitted_work_done`.
4. Dawn host: the same blit over `SharedTextureMemory` with
   `BeginAccess`/`EndAccess`, enabling the shared-memory and multi-planar
   features internally on the guest's device while guests still cannot name
   them [output-sync §3.3 item 5].
5. JS host: make the embedder hook `copyExternalImage`
   (`WGPU/js/webgpu_host.js:3187-3207`) reachable as the guest import; an
   external-image map `id -> VideoFrame` per device-owning worker, filled from
   a `MessagePort`; a hook like `__wasmerWebGpuGetCanvas` through which the
   SDK hands that port to the media worker; the target id registered in the
   SDK's shared memory.
6. M5: lift the external-texture binding refusal (`WGPU/src/host/bind.rs:88-89,
   171-174`), create `ExternalTexture` table entries (`WGPU/src/host/table.rs:20, 90`),
   add the two reserved imports; wgpu 30 for dmabuf import
   [linux §1.6], which the lockfile pin currently blocks
   (`WGPU/Cargo.toml:49-51`).

A change in wasmer-gui is wanted but not required: predicted present time and
refresh interval on `WindowRedrawRequested`, behind a feature
[output-sync impl 13].

### 6.5 Zero-copy roadmap per host

"CPU" counts copies of decoded pixels by the CPU; "GPU" counts GPU-side copies
before the guest's own draw.

| Host | v0 (copy to texture) | Later | Proven in the research | Unproven |
|---|---|---|---|---|
| Browser, Chrome/Edge, Safari 26 | 0 CPU, 1 GPU (`copyExternalImageToTexture`) | `importExternalTexture`: 0/0, but Graphite cannot sample `texture_external`, so Nauta keeps the copy [output-sync §3.1] | The call takes a `VideoFrame`, works in workers, exists in the JS host today [output-sync §2.1, §1.2] | That a frame sent to another worker stays zero-copy [webcodecs §5.3]; per-frame hand-off cost at 60 fps [output-sync OQ 6] |
| Browser, Firefox | copy via `VideoFrame` not supported [webcodecs §5.4]; host tries `createImageBitmap(frame)` then copy [I]; else `FrameExport` is absent and the guest uses `CopyTo` + `wgpuQueueWriteTexture` (2 CPU) | `importExternalTexture` (Firefox 144, Windows only) | nothing | everything in this row |
| macOS, wgpu/Metal | 0 CPU, 1 GPU (IOSurface planes as `MTLTexture`s, host blit) | planes import: 0/0 | Each step of the chain exists in wgpu 29 [apple §6.2] | The chain end to end, validation of hal textures, colour [apple OQ 4] |
| macOS, Dawn | same through `SharedTextureMemoryIOSurface` | planes or external texture: 0/0 | Dawn's own macOS video test takes this path [output-sync §2.2] | Integration in wasmer-webgpu's Dawn host |
| Windows, wgpu/DX12 | 0 CPU, 2 GPU (decoder slice to shareable NV12 on D3D11, then blit on D3D12) | planes: 1 GPU; 0 if the driver decodes into single shareable textures | The copy-to-shareable design is what Firefox ships [windows §3.2]; wgpu wraps an `ID3D12Resource` [windows §1 item 5] | D3D11-to-D3D12 synchronisation without fences in wgpu-hal [windows OQ 5]; single-texture decode share [windows OQ 1, 2] |
| Linux, wgpu 29/Vulkan | 1 CPU (`CopyCpu`: no dmabuf import in wgpu 29 [linux §1.6]) | wgpu 30: 0 CPU, 1 GPU via single-plane dmabuf import of separate layers; Vulkan Video on the renderer's device: 0/0 | `vaExportSurfaceHandle` separate layers; wgpu 30 `texture_from_dmabuf_fd` [linux §1.2, §1.6] | Whether drivers accept R8/GR88 imports with the decoder's modifier [linux OQ 1] |
| Any host, software frames | 1 CPU (module or host memory to the GPU staging buffer), 1 GPU | same | Today's FFmpeg path costs the same single copy [nauta §1.3] | none |

Concrete flaw in a converged point, stated as asked: "copy into a guest
texture is the only shape both hosts can do today" is true of the call, but in
a browser the call can only run in the worker that owns the `GPUDevice`, and
the `VideoFrame` has to be in that worker first [output-sync §2.1]. With stock
wasmer-webgpu that worker is the guest's own. Requirement (6) of this stance
therefore holds for decode, events, audio and read-back, and **cannot** hold
for the GPU path, which inherits wasmer-webgpu's JSPI requirement
[siblings §3b]. Section 8.4 says exactly where the dependency sits.

---

## 7. Audio output and the clock

### 7.1 Model

- Push into a host ring; the device side drains it; no guest code on the
  audio thread [prior-art §15b].
- Created paused on the default output. The stream follows the system default
  device; the guest is told, not asked [prior-art impl 15].
- Several outputs per instance; the host mixes (one device stream natively,
  one worklet node per output in a browser) [output-sync §5.2].

### 7.2 Formats and resampling

- Interleaved f32 is required of every host (Web Audio is float-only; cubeb
  and cpal take f32 [output-sync §5.2]). S16 is a feature, converted by the
  host.
- The guest picks the rate; the host resamples when the device differs
  (`flags & Resampling`). `preferredSampleRate` lets a guest with its own
  resampler avoid a second one. The host never changes the hardware device's
  rate, which would affect other applications [apple impl 16].
- Channels: 1 or 2 in v0; `channelMask` is in the descriptor for later.
- Rate change with pitch preservation is not in v0 (`AudioTimeStretch`
  reserved); low-latency live players need it [mse §5.3 item 6]. Until then
  the guest stretches or does without. [I]

### 7.3 The position snapshot

`(framesPlayed, hostTime)` means: of the frames the guest wrote, frame number
`framesPlayed` is at the output at `hostTime`, by the host's best estimate.
This is `getOutputTimestamp()` and cubeb's position plus latency in one call
[output-sync §5.2]. Decisions the research left open [output-sync OQ 10]:

- The pair already includes device latency. A backend that cannot estimate it
  sets `LatencyUnknown` and reports frames handed to the device at the time
  they were handed over; `outputLatency` is then 0.
- Underrun silence is not counted in `framesPlayed`; the position stands
  still through a gap, as Chromium's `AudioClock` does [prior-art §15b].
- `Flush` reduces `framesWritten` by what it dropped; `framesPlayed` never
  decreases.
- A snapshot may be up to one device period old natively. In a browser the
  page publishes it a few times a second [output-sync §5.3]; when it is older
  than 50 ms the host sets `Estimated` and extrapolates. [I]

### 7.4 Underrun, device change, autoplay

| Situation | What the host does | What the guest sees |
|---|---|---|
| Ring empty while Running | plays silence, keeps the stream [prior-art §14 mistake 16] | `AudioOutputUnderrun` (mailbox), counters in the position |
| Default device changed | rebuilds on the new device, keeps the handle and queued frames where it can | `AudioOutputStateChanged{DeviceChanged, Discontinuity}` with the new rate and latency; re-read the position. Bluetooth latency is 100-300 ms and changes here [output-sync §6.3] |
| No device | `Lost`, or a null sink when the embedder's policy says so | state, `NullSink` flag |
| Browser, no user activation yet | `AudioContext` stays `suspended` [output-sync §5.1]; the page half resumes it on the next real input event, which wasmer-gui's page script already listens for (`GUI/js/gui_page.js:1228` via [output-sync §5.2]) | `SetPlaying(true)` yields `Blocked`; `framesPlayed` stands still; later `Running{GestureReceived}`. `WMEDIAAudioOutputInfo.flags & GestureRequired` tells in advance, so a guest browser can reject `play()` as a real one does [mse impl 13] |
| Platform interruption | follows the platform | `Interrupted`, then `Running{Resumed}` |

### 7.5 Syncing video to audio and to wasmer-gui redraws

The guest owns the media clock [output-sync §6.1]. At each
`WGUIEventType_WindowRedrawRequested`:

```
p      = wmediaAudioOutputGetPosition(out)
T      = predicted present time           (gui feature, section 6.4; until then: now + refresh interval)
if p.state == Running and audio track active:
    media(T) = anchorMedia + (p.framesPlayed - anchorFrames) / p.sampleRate + (T - p.hostTime) / 1e9
else:                                      (no audio, Paused, Blocked, Lost)
    media(T) = wallAnchorMedia + (T - wallAnchorHost) * rate / 1e9
show the delivered frame with timestamp <= media(T) < timestamp + duration; close older ones
```

- All three inputs are on one clock: `wmediaInstanceGetTime` is the clock of
  `wguiInstanceGetTime` and of gui event timestamps [output-sync §6.1, impl 12].
- The fallback branch is mandatory, so that video does not stall when the
  only clock stops [prior-art §14 mistake 21].
- Drop and repeat decisions and `getVideoPlaybackQuality` stay in the guest
  [output-sync §6.2].
- In a hidden tab no redraw arrives [output-sync §1.4] while audio keeps
  rendering; the guest must refill from `AudioOutputWritable`, which reaches
  it through the wait, not through a redraw.

---

## 8. Browser host architecture

### 8.1 Who owns what

```
 page thread (never blocks)          media worker (event loop always free)       guest worker(s) (may sit in Atomics.wait)
 ┌───────────────────────────┐       ┌──────────────────────────────────┐       ┌───────────────────────────────────┐
 │ media_page.js             │       │ media_worker.js                   │       │ wasm guest                         │
 │  AudioContext             │       │  VideoDecoder, AudioDecoder       │       │  imports served by the media core  │
 │  AudioWorkletNode per out │       │  VideoEncoder, AudioEncoder       │       │  (Rust in the SDK's shared module) │
 │  resume() on a gesture    │       │  VideoFrame table (slot -> frame) │◀─cmd──│  Decode: copy chunk into the arena,│
 │  getOutputTimestamp ─▶ SAB│       │  codec-module workers' parent     │  ring │   push a command, notify           │
 └─────────────┬─────────────┘       │  writes records, Atomics.notify ──┼──────▶│  PollEvents: read the shared queue │
               │ SAB ring                └───────────────┬──────────────┘       │  WaitEvents: Atomics.wait, or the  │
 ┌─────────────▼─────────────┐                       │ postMessage(frame)       │   gui wait woken by the media waker│
 │ AudioWorkletProcessor     │                       ▼  (serialized: a clone)   └────────────────┬──────────────────┘
 │  drains the ring, stamps  │       ┌──────────────────────────────────┐                        │ if it owns the device
 │  (frames, currentFrame)   │       │ device-owning worker: webgpu host │◀───────────────────────┘
 └───────────────────────────┘       │  external image map id -> frame   │  wgpuWasixQueueCopyExternalImageToTexture
                                     │  GPUDevice, copyExternalImage     │
                                     └──────────────────────────────────┘
```

| Object | Owner | Why |
|---|---|---|
| WebCodecs codecs | media worker | Their outputs are tasks on the owning global's event loop [webcodecs §1.3]; a guest worker that blocks never runs them [prior-art impl 4] |
| `VideoFrame`s | media worker holds the reference; a serialized clone is sent to the device's worker on export | Serialisation acts like `clone()`: two objects, one resource, no pixel copy [webcodecs §3.5]. The media worker's copy serves `CopyTo` and re-export after a device replacement [nauta §5.6] |
| `AudioData` | nobody: copied to f32 in the host PCM arena at output and closed at once | `AudioData.copyTo` is synchronous [webcodecs §4]; the arena makes `wmediaAudioDataCopyTo` a plain copy |
| `GPUDevice` | whichever worker wasmer-webgpu puts it in: the guest's worker today [siblings §7], or Nauta's shared GPU owner (`tools/wasix/browser-page/shared-gpu-owner.js:138-146`) | unchanged by this design |
| `AudioContext`, worklet node | page thread | `AudioContext` is `[Exposed=Window]` [output-sync §5.1] |
| Audio ring, position words | shared memory | the documented worklet pattern [output-sync §5.1] |
| Handle tables, event queue, command ring, chunk arena, PCM arena, policy, limits, capability cache | Rust core inside the SDK's wasm module, whose one memory every thread shares | gui's model: "No message is posted, and the guest needs no JSPI to wait" (`GUI/docs/architecture.md:241-247` via [siblings §3a]) |
| Wasm codec modules | one dedicated worker per module instance, plain `WebAssembly.instantiate` | a 7 ms software decode must not hold up the media worker's callbacks [I] |

### 8.2 Data paths

- **Guest to media worker**: the import copies the access unit into the chunk
  arena (bounded by `maxPendingBytes`), appends a command to a
  single-producer ring in shared memory and wakes the media worker:
  `Atomics.notify` where the worker waits with `Atomics.waitAsync`, else one
  empty `postMessage` (gui's guest-to-page direction does the same,
  [siblings §3a]). Sending needs no event-loop turn in the sender. Nauta's
  shared GPU owner already runs a command queue this way
  (`tools/wasix/browser-page/shared-gpu-owner.js:3-11`).
- The media worker builds the `EncodedVideoChunk` from a view on the arena;
  the constructor copies and accepts shared buffers [webcodecs §8.1].
- **Media worker to guest**: the media worker calls an exported function of
  the SDK module that writes the record into the lock-free queue, bumps the
  instance's epoch word and `Atomics.notify`s it, then calls the embedder's
  waker (the gui context's `event_waker()`, [siblings §3c]). A guest parked
  in `memory.atomic.wait` wakes; a guest suspended on `Atomics.waitAsync`
  wakes too. No message, no JSPI.
- **Read-back**: the guest thread sleeps on a word; the media worker runs
  `frame.copyTo(view on the guest's memory)` and notifies.
- **Audio**: `wmediaAudioOutputWrite` is a copy from guest memory into the
  ring in the calling worker; the worklet's `process()` reads 128 frames,
  writes silence and counts when short, and stores
  `(framesConsumed, currentFrame)`; the page stores `getOutputTimestamp()`
  and `outputLatency`; the core converts with both `performance.timeOrigin`
  values [output-sync §5.3].

### 8.3 Is JSPI required?

| Function group | Needs JSPI | Needs the guest worker's event loop |
|---|---|---|
| Decode, encode, all records, capability queries | no | no |
| `wmediaInstanceWaitEvents` (blocking form, 8 ms slices like gui) | no | no |
| `wmediaVideoFrameCopyTo`, audio data copy | no | no |
| Audio output and its clock | no | no |
| `wgpuWasixQueueCopyExternalImageToTexture` with the device in the guest's worker | yes, as all of wasmer-webgpu does there [siblings §3b] | one turn between export and copy, which a suspended import provides |
| The same with the device in a separate GPU owner worker | no | no |

Consequence: a guest that does not use WebGPU (software rendering through
`wguiWindowPresentPixels`, or audio only) gets decode and audio in a browser
without JSPI. Nauta already idles in a JSPI-suspended gui wait
(`docs/research/browser-scheduling-and-threads-2026-10-19.md:151-167`), so
for it the frame usually has arrived before the copy call and the import
returns without suspending. [I] for "usually"; M0 measures it.

### 8.4 The export path in detail

1. `wmediaVideoFrameExport(frame, target)`: the core mints the id, appends an
   export command; the media worker posts `{id, frame}` (serialized, not
   transferred) on the port of `target`'s worker.
2. That worker's webgpu host stores `id -> VideoFrame` when the message is
   delivered.
3. The copy import looks the id up. Present: `copyExternalImageToTexture`,
   then `close()` on the clone at once, because the copy is captured at the
   call [webcodecs §5.2]. Absent: it awaits the port message (suspending),
   with the kill flag polled as elsewhere [siblings §3b].
4. `wmediaVideoFrameClose` on a frame that was exported but never copied
   sends a close for the clone; until it is delivered the clone holds the
   decoder resource, which the budget accounts for.

Calling `Export` early (when the guest queues the frame, not when it draws
it) makes step 3 find the frame. That is why `Export` is its own call and not
folded into the copy.

### 8.5 Browsers lacking pieces

| Gap | Behaviour |
|---|---|
| No WebCodecs at all (Firefox for Android [webcodecs §6.1]) | class `Platform` absent; answers `NoBackend`, or class `WasmModule` when the embedder passed codec modules; else the guest's own decoder |
| Safari 16.4-18.x: video codecs, no `AudioDecoder` [webcodecs §6.1] | audio kinds answer through a Wasm codec module or `NoBackend`; video unaffected |
| AV1 without hardware in Safari, HEVC without a platform decoder in Chrome [webcodecs §6.2] | `supported = false, reason = Profile` or `NoBackend`, from the browser's own `isConfigSupported` |
| Firefox: no `copyExternalImageToTexture(VideoFrame)` [webcodecs §5.4] | section 6.5 row "Firefox"; `paths` says `CopyCpu` or the feature is absent |
| No JSPI | wasmer-webgpu is unavailable (the SDK refuses it [siblings §3b]); media works for non-WebGPU guests |
| No `Atomics.waitAsync` in the media worker | `postMessage` kicks |
| No AudioWorklet, or `AudioContext` refused | feature `AudioOutput` absent, or a null sink if policy asks for one |
| Background tab reclaim of a decoder [webcodecs §1.9] | `CodecLost{Reclaimed}` |
| Browser coarsens capability answers [webcodecs §6.3] | passed through; the host adds nothing it does not know |

---

## 9. Native host architecture

### 9.1 Threads

```
guest thread(s)                    wasmer-media in the runtime process                          outside the process
wmediaCodecDecode ──copy──▶ chunk arena ──cmd──▶ codec thread (one per codec; MTA on Windows [windows §9])
                                                  │ parameter-set sniff, bounds, policy, limits (Rust)
                                                  ├─ Platform ── VTDecompressionSession (async) ─────────▶ VTDecoderXPCService
                                                  │              decoder MFT / VA-API (driver code in process)   [M6: media helper]
                                                  ├─ WasmModule ─ codec instance: own Store, memory cap, deadline
                                                  └─ HostNative ─ memory-safe Rust decoders; opt-in native libraries
   backend threads (VT output callback, MF work queue) ──▶ reorder queue ──▶ frame table ──▶ event queue ──notify──▶ waiters
wmediaAudioOutputWrite ──copy──▶ SPSC ring ◀── device callback thread: drain, resample, mix, stamp (frames, instant)
wasmer-webgpu host ── ExternalImageProvider::open(id) ──▶ Arc<dyn ExternalImage>
```

- Imports never run backend code on the guest's thread. VideoToolbox is used
  asynchronously; the synchronous write-returns-when-decoded protocol of the
  file device is not carried over [apple impl 4].
- Nothing media runs on the window thread [windows §9].
- Every import runs inside an autorelease pool on Apple [siblings §5].
- Waits sleep in 50 ms slices and check kill, as gui does [siblings §3a].

### 9.2 Backends, per OS, in order

| OS | Video decode | Audio decode | Audio output | Encode (M5) |
|---|---|---|---|---|
| macOS | VideoToolbox: H.264, HEVC, VP9 after `VTRegisterSupplementalVideoDecoderIfAvailable`, AV1 where hardware exists [apple §2.7]. Then Wasm modules | AudioToolbox for the AAC family (OS-licensed); Wasm modules or memory-safe Rust for the rest | cpal, default-output unit that follows the default device [apple §7] | VideoToolbox H.264/HEVC [apple impl 18] |
| Windows | 1. decoder MFTs (H.264 in box; HEVC, AV1 where packs exist) on a D3D11 device on the renderer's adapter, copy to a shareable NV12 pool [windows impl 12, §1 item 4]. 2. direct DXVA with a sandboxed parser front-end for VP9/AV1/HEVC [windows §3.3]. Then Wasm modules | MF AAC; Wasm modules | cpal, WASAPI shared mode [windows §7] | hardware encoder MFTs |
| Linux | 1. VA-API through `cros-codecs`, `libva` loaded at run time [linux §1.8]. 2. Vulkan Video. 3. V4L2 stateful. Then Wasm modules. NVDEC not at all | Wasm modules; memory-safe Rust (FLAC, Vorbis, MP3) | cpal: PipeWire, PulseAudio, ALSA [linux §2.2] | VA-API where present |
| Any | headless backend, always compiled | same | null sink with a real or manual clock | test codec |

Every backend is probed at run time; one binary runs where none exists
[linux impl 11]. N editions of Windows have no Media Foundation
(`MFStartup` returns `E_NOTIMPL` [windows §3.2]): class `Platform` is absent
and answers carry `ComponentMissing`.

### 9.3 Where bitstream bytes are parsed

| Backend | Configuration record and headers | Slice and entropy decode | `isolation` reported |
|---|---|---|---|
| VideoToolbox | host Rust sniffer; format description built from validated parameter sets | sandboxed decoder service and hardware [apple §9] | `OutOfProcess` (see OQ 5: some decoders may run in the caller) |
| Decoder MFT | Microsoft or vendor DLL in the host process [windows §9] | driver, hardware | `InProcess` |
| Direct DXVA, VA-API, Vulkan Video | parser: Rust in process at first; a Wasm front-end module from M6 | driver, hardware | `InProcess` |
| WebCodecs | the browser's processes | same | `OutOfProcess` |
| Wasm codec module | the module | the module | `Sandboxed` |
| Memory-safe Rust decoder (Symphonia) | host | host | `InProcessMemorySafe` |
| Native library (dav1d, libopus, system FFmpeg) | host | host | `InProcess` |
| Any of the above behind the helper (M6) | helper | helper, driver | `OutOfProcess` |

Independent of backend, the host bounds-checks every configuration record,
enforces declared and embedder size limits before submission, and caps
in-flight frames per guest [apple impl 19, linux §6.4]. This is option G of
[linux §6.3]: it is not a sandbox and the design does not claim it is.

### 9.4 Process model

- M1-M5: backends in the runtime process, gated by policy (section 10.4).
- M6: `wasmer-media-helper`, one sandboxed process per `MediaCtx` (Seatbelt,
  AppContainer, seccomp profiles [linux §6.3 option C]). The core's command
  ring and chunk arena become shared memory; frames come back as IOSurface
  Mach ports, DXGI NT handles or dmabuf fds; a helper crash is
  `CodecLost{BackendFailed}`. The header, the records and the webgpu contract
  do not change, because no v0 import depends on backend state in the same
  call (section 2.1). [I]; whether Wasmer's embedding model can host such a
  child on all three desktops is open [linux OQ 9].

### 9.5 The headless host: reference and oracle

It is to media what `HeadlessSystem` is to gui [siblings §4, linux §7.4].

- **Test codec** `wmedia-test` (video) and `wmedia-test-pcm` (audio). A chunk
  is a 32-byte header `{magic, flags (key, error-to-inject), width, height,
  timestamp, duration, seed, reorder slot}`; the decoded frame is a pattern
  computed from the seed, in I420, NV12 or P010; the description declares the
  reorder depth. The encoder is the inverse. Frame hashes are the same on
  every platform.
- It is implemented twice on purpose: as native Rust (class `HostNative`) and
  as a Wasm codec module (class `WasmModule`), so class policy and the module
  path are exercised without a real codec or a licence.
- **Manual clock** (`HeadlessClock::{Real, Manual}` as in gui,
  `GUI/src/headless.rs:1-49` via [linux §7.1]) and a **null audio sink** that
  consumes at the stream's rate, with configurable latency.
- **Scripts** (JSON, one step at a time, each when the guest has dealt with
  the one before [siblings §4]): the capability table ("this host has
  hardware H.264 and nothing else"), session loss after N chunks, reclaim,
  policy change, a stalled backend, device change, autoplay block, underrun.
- **Oracle use.** `tests/manifest.json` programs produce transcripts of
  records. The same binaries run on the headless host natively, on the
  headless backend inside the JS host in Chrome, and (the subset that needs
  no script) on real backends. For real codecs the oracle is the same stream
  through a Wasm codec module: record sequences must match, and frame hashes
  through `CopyTo` must match for conformant streams, since these codecs
  specify decoding bit-exactly. [I] for the bit-exact comparison on hardware
  decoders; OQ 10.
- The usual sibling tests apply unchanged: `abi_check`, `header_use`,
  `link_all`, `abi_sweep`, `newer.c`, `misuse.c`, `killed.c`, `threads.c`,
  `budget.c`, embedder tests, a loom model of the wait path [siblings §4].

---

## 10. Software codecs, licensing and policy

### 10.1 Where software decoders live

| Placement | Class | Isolation | Licence carried by | Default host |
|---|---|---|---|---|
| Guest ships its own (Nauta's FFmpeg today) | outside this API | the guest's sandbox | the guest's distributor | n/a; frames enter through `wmediaInstanceCreateVideoFrame` or `wgpuQueueWriteTexture` |
| Host-loaded Wasm codec module | `WasmModule` | `Sandboxed` | whoever distributes the module | the loader, and the test codec module |
| Host, memory-safe Rust (Symphonia: FLAC, Vorbis, MP3, PCM) | `HostNative` | `InProcessMemorySafe` | host distributor; royalty-free formats only | cargo feature `sw-audio`, on in the CLI build [I] |
| Host, native library (rav1d/dav1d, libopus; system FFmpeg or Cisco's OpenH264 binary loaded at run time) | `HostNative` | `InProcess` | host distributor, or the party that installed the library [linux §5.2, §5.4] | never in `default`; per-codec cargo features |
| OS and hardware | `Platform` | per backend (section 9.3) | OS or hardware vendor [linux §5.5] | target-gated features; no codec code in the binary |

What the default host ships, by codec:

| Codec | Default source | Note |
|---|---|---|
| H.264, HEVC | `Platform` only | never compiled in [linux impl 14] |
| AAC | `Platform` only (AudioToolbox, MF, the browser) | no free tier exists [linux §5.1]; on Linux the default answer is `NoBackend` unless the embedder adds a module |
| VP9, AV1 | `Platform`; a Wasm module if the embedder adds one | Wasm speed for these is unmeasured [linux OQ 6] |
| Opus | Wasm module shipped as a separate package [I]; `sw-opus` opt-in | royalty-free [linux §5.3] |
| FLAC, Vorbis, MP3, PCM | memory-safe Rust | |
| `wmedia-test*` | always | |

### 10.2 The codec-module interface

A codec module is a freestanding `wasm32` module (no WASI imports, so that a
browser can instantiate it with `WebAssembly.instantiate` as easily as Wasmer
can). The same file serves both hosts. It exports `wasmer_media_codec_v0`:

```c
uint32_t wmc_abi_version(void);
/* JSON: [{ "kind": "video-decoder", "codec": "avc1", "profiles": [...], "max": [w, h], "form": "full" | "front-end" }] */
uint32_t wmc_describe(uint8_t* buffer, uint32_t capacity);
void*    wmc_alloc(uint32_t size);   void wmc_free(void* p);
uint32_t wmc_open(uint32_t kind, const char* codec, uint32_t codec_len, const uint8_t* description, uint32_t description_len,
                  const wmc_limits* limits);                      /* -> codec id, 0 on failure */
int32_t  wmc_send(uint32_t id, const uint8_t* data, uint32_t size, int64_t timestamp, uint32_t flags);   /* 0, AGAIN, or error */
int32_t  wmc_receive(uint32_t id, wmc_output* out);               /* a picture lent from module memory, PCM, or AGAIN/EOF */
void     wmc_release(uint32_t id, uint32_t picture);              /* the host is done with a lent picture */
int32_t  wmc_drain(uint32_t id);     void wmc_reset(uint32_t id);     void wmc_close(uint32_t id);
```

- Synchronous send/receive is right here, though it was rejected for the
  guest ABI: a software codec in its own instance is time-invariant, which is
  the premise libavcodec's contract rests on [prior-art §15a].
- The host adds everything else: threads, the event queue, reordering checks,
  budgets, timestamps, policy.
- Pictures are lent, not copied: the host uploads straight from the module's
  memory, so the software path costs one CPU copy, as FFmpeg-in-guest does
  today [nauta §1.3].
- Limits per instance: memory cap, a deadline per `wmc_send`, a picture-size
  cap; a trap or a blown limit is `CodecLost{BackendFailed}` or
  `CodecError{Limit}`. [I]
- `form: "front-end"` modules output normalized picture parameters and slice
  ranges instead of pictures, for stateless native backends (section 2.5).
  Not in M1-M5.
- v0 modules are single-threaded. Measured for FFmpeg H.264 in Wasm on one
  thread: 135 fps (Cranelift) to 169 fps (LLVM) at 1080p [linux §4.2]. So
  1080p60 H.264 fits; 4K and high-resolution VP9/AV1 need class `Platform`.

### 10.3 Licensing position

- The host binary contains no royalty-bearing codec by default. A module is a
  separately distributed package with its own copyright and patent position
  [linux §4.2, impl 15].
- Whether distributing a codec module through a package registry makes the
  registry operator a codec distributor is unresolved and needs counsel
  [linux OQ 8d]. Until then the project publishes modules for royalty-free
  codecs only. [I]
- Nauta's guest FFmpeg build (LGPL, H.264 and AAC only [nauta §1.3]) can be
  repackaged as a module by whoever ships Nauta; that changes where the code
  runs, not who distributes it. [I]

### 10.4 Embedder policy and limits

```rust
pub struct MediaPolicy {
    pub decoder_classes: CodecClassSet,     // {Platform, HostNative, WasmModule}
    pub encoder_classes: CodecClassSet,
    pub isolation: IsolationSet,            // which WMEDIAIsolation levels may touch guest bytes
    pub codecs: CodecFilter,                // allow or deny by family, e.g. deny "hev1", "hvc1"
    pub audio_output: AudioOutputPolicy,    // Deny | Device | NullSink
    pub frame_readback: bool,               // wmediaVideoFrameCopyTo
    pub frame_export: bool,                 // wmediaVideoFrameExport
    pub report_unsupported_reason: bool,    // false: every refusal reads NoBackend
}
impl MediaPolicy {
    /// Default. Wasm modules, memory-safe host decoders, and platform decoders only when
    /// they run out of process (macOS VideoToolbox, a browser, the helper once it exists).
    pub fn untrusted() -> Self;
    /// Adds in-process platform decoders (MFT, VA-API, DXVA) and in-process native libraries.
    pub fn desktop() -> Self;
    /// No decoder and no encoder; audio output per `audio_output`.
    pub fn none() -> Self;
}

pub struct MediaLimits {                    // defaults [I]
    pub max_instances: u32,                 // 4
    pub max_codecs: u32,                    // 16
    pub max_platform_sessions: u32,         // 8: hardware sessions are scarce [mse §5.3 item 7]
    pub max_open_frames_per_codec: u32,     // 16
    pub max_frames: u32,                    // 64 handles, clones included
    pub max_frame_bytes: u64,               // 512 MiB of decoded backings, host and GPU memory
    pub max_coded_size: (u32, u32),         // 8192 x 8192
    pub max_chunk_bytes: u32,               // 8 MiB
    pub max_pending_chunk_bytes: u32,       // 16 MiB per codec
    pub max_audio_data_bytes: u64,          // 8 MiB of PCM per codec
    pub max_audio_outputs: u32,             // 8
    pub max_audio_ring_ms: u32,             // 2000
    pub max_pending_events: u32,            // 1024
    pub max_pending_requests: u32,          // 64
    pub max_codec_module_memory: u64,       // 256 MiB per module instance
    pub codec_module_deadline_ms: u32,      // 250 per access unit
}
```

- A feature is "the host can do it and the embedder allows it"; policy shows
  up in `wmediaHasFeature`, in support answers and in `InstanceInfo`
  [siblings §1].
- Refusals are `Denied` and `LimitExceeded`; `ctx.usage()` reports live
  totals [siblings §5].
- These replace Nauta's `BIB_MEDIA_CODECS=software` and
  `BIB_MEDIA_HARDWARE=0` switches (`docs/plans/youtube-playback.md:127-130`).
- JS SDK: `sandboxes.create({ media: { policy, limits, codecModules } })`,
  plain data validated in Rust, as gui's options are [siblings §5]. CLI:
  `--experimental-media`, `--media-policy=untrusted|desktop|none`,
  `--media-codec-module=<path>`.
- The default is `untrusted`. On Windows and Linux that means no hardware
  decode until the embedder opts in or the helper exists. This is the stance's
  one visible product cost and it is deliberate; the Nauta launcher opts into
  `desktop`, which is the exposure it has today
  (`docs/plans/youtube-playback.md:121-122`).

---

## 11. DRM/EME and the host-composited layer

Position: **not in v0, and v0 is shaped so that neither needs a v1.**

- The codec tier cannot carry DRM in a browser: WebCodecs has no encrypted
  chunks and the only prototype still needs MSE [webcodecs §7.2].
- Natively, hardware-secure paths never give frames to the application
  [mse §4.3]. DRM therefore needs a host-owned renderer fed encoded samples
  and an opaque layer [mse §4.4, output-sync §4], which is class `Platform`
  by definition, with a CDM this project cannot simply load (Widevine is
  licensed to browser vendors [mse §4.4]).
- YouTube, Shorts, TikTok, Twitch, X, Instagram and Vimeo's ordinary
  catalogues need no EME [mse §4.5]. Clear Key can be done wholly in the
  guest [mse §4.4].
- From a security-first stance DRM is the opposite trade: more privileged
  host code in exchange for content. It must be an embedder decision
  (`protected_content`, default off) when it exists.

What is reserved (section 2.3): the must-understand `ChunkEncryption` struct
(scheme, key id, IV, subsample map, crypt/skip pattern [mse §4.4 item 4]);
`WMEDIAFrameStorage_Opaque`, with `CopyTo` and `Export` already specified to
answer `Denied` for it; handle types and event ranges for renderer, layer,
timebase, key system and key session; features `SampleRenderer`,
`VideoLayer`, `Timebase`, `KeySystems`, `ByteStreamAppend`.

The layer itself belongs to wasmer-gui, which owns the window and its
composition tree [windows OQ 3]; wasmer-media would bind a renderer to a
layer named by a gui-minted selector, the same pattern as surfaces and
external images. The layer also serves the two non-DRM wins: overlay-plane
power use and video that stays smooth while the guest's main thread is busy
[output-sync §4]. Nauta's remaining drops have that cause [nauta §5.3], but
its planned fix is a compositor-thread video node [nauta §5.3], which v0
already serves because frame handles work on any guest thread.

---

## 12. Nauta integration

### 12.1 Deleted, kept

| Deleted or replaced | By |
|---|---|
| `tools/wasix/browser-page/native-media.rs`, `src/native/media/HardwareVideoDecoder.{h,cpp}` | the native host |
| `src/napi/bindings/MediaSourceBindings.cpp:241-549` (NAPI WebCodecs provider) | the JS host |
| Plane pool and uploads in `src/embedder/BibMediaCodec.cpp:31-55,156-237` | `Export` + `wgpuWasixQueueCopyExternalImageToTexture` into pooled `rgba8unorm` textures |
| Guest-side pts sort and reorder heuristics in `src/native/media/MediaDecoder.cpp:205-213,453-458` | host reordering |
| The timestamp-set emulation of decode-only (`MediaSourceBindings.cpp:256,307,539`) | `WMEDIAChunkFlags_DecodeOnly` |
| `BIB_MEDIA_CODECS`, `BIB_MEDIA_HARDWARE` | `MediaPolicy` on the launcher |
| FFmpeg in the guest as the default non-macOS path | optional: a codec module, or kept in the guest as the last fallback |

Kept: `BibSourceBuffer`, `BibMSEPlayer`, `FragmentedMP4`, `ProgressiveMP4`,
the pacing logic, WebCore's MSE [nauta impl, closing list].

### 12.2 Seams

The seam is `src/embedder/BibMediaCodec.h:11-26`.

| Nauta seam | wasmer-media |
|---|---|
| `codecAvailable`, `maximumAVCLevel`; `MediaPlayerFactory::supportsTypeAndCodecs` (`BibMediaSource.cpp:637-649`) | one `wmediaInstanceQuerySupport` batch at engine start over the configurations sites ask about; `wmediaInstanceGetSupport` afterwards; re-query on `CapabilitiesChanged`. Advertise only `supported && smooth != No` |
| `configureCodec` | `wmediaInstanceCreateCodec` + `wmediaCodecConfigure{Video,Audio}Decoder` |
| `reconfigureCodec` | `Configure` again on the live codec |
| `destroyCodec` | `wmediaCodecDestroy` |
| `codecReady`; `SourceBufferPrivate::isReadyForMoreSamples` / `notifyClientWhenReadyForMoreSamples` | `Decode` not returning `WouldBlock`; `CodecWritable` |
| `decodeSample(id, bytes, pts, duration, sync, display)` | `wmediaCodecDecode` with `Key`, `DecodeOnly`, `cookie` |
| `drainCodec` | `wmediaCodecDrain(tag)` |
| `BibSourceBuffer::flush` on seek (today destroys and reopens the decoder, `BibMediaSource.cpp:229-237`) | `wmediaCodecReset` |
| `presentCodec(id, seconds, playing)` | guest picks among delivered frames (section 7.5), then `Export` + copy |
| `refreshGPUFrame` after a device replacement | `Export` to the new target + copy; the frame outlives the device |
| `mediaSourceCodecEvent(id, failed, ready)` | `CodecConfigured`, `CodecLost`, `CodecError` |
| `mediaSourceCodecGPUFrame` / `mediaSourceCodecFrame` | `VideoFrameOutput` |
| `mediaSourceCodecDropped` | `ChunksDropped`, plus the guest's own late-frame count |
| `mediaSourceCodecAudio` (PCM, dropped today, `BibMediaSource.cpp:419-423`) | `AudioDataOutput` then `wmediaAudioOutputWriteData` |
| Player clock `m_time` (`BibMediaSource.cpp:519-536`) | audio position when a track has audio; the existing display-refresh clock otherwise |
| Event pump | the engine's existing `wguiInstanceWaitEvents` returns `Woken`; it then calls `wmediaInstancePollEvents`. A generation check on decoder events already exists (`BibMediaCodec.cpp:74-85,115-118`) and becomes the epoch |
| Compositor-thread video node (planned) | frame handles are valid on every guest thread; the compositor thread exports and copies on its own device |
| WebCodecs web API creator (`WK/platform/VideoDecoder.h:76`) | the same codec functions, later |
| `maximumAVCLevel` cap at 4.2 for wasm32 memory (`BibMediaCodec.cpp:94-99`) | gone: frames stay on the host |

### 12.3 Copies of decoded pixels per frame

| Host and path | Today | v0 | After the reserved zero-copy step |
|---|---|---|---|
| In-tab, WebCodecs | 3 CPU copies of RGBA plus an upload; about 10% dropped at 480p60 [nauta §1.4] | 0 CPU, 1 GPU blit | unchanged for Graphite (section 6.5) |
| macOS, VideoToolbox | 2 CPU (`pread`, `wgpuQueueWriteTexture`) plus the staging-to-texture copy [nauta §1.2] | 0 CPU, 1 GPU blit | 0 CPU, 0 GPU with plane import |
| Native, FFmpeg in the guest | 1 CPU [nauta §1.3] | 1 CPU if moved to a codec module (lent picture to staging), plus the blit | same |
| Windows, MFT | no backend | 0 CPU, 2 GPU | 0 CPU, 1 GPU |
| Linux, VA-API | no backend | 1 CPU with wgpu 29 | 0 CPU, 1 GPU with wgpu 30 |

Compressed input goes from five copies natively [nauta §1.2] to three: parser
to `EncodedSample`, the import's copy into the arena, the backend's block
buffer. The guest also stops holding decoded frames: the 32 MiB plane budget
and the twelve-sample queue (`MediaDecoder.cpp:28-30`) go away.

The v0 blit costs Nauta one thing: frames become RGBA textures, so Graphite's
YUV sampling path (`src/graphics/GraphiteBackend.cpp:597-619`) is not used
until plane import exists.

---

## 13. Milestones

Ordered so that the assumption most likely to kill the design is tested
first. All targets are mine [I] unless a baseline is cited; hardware is the
Apple M-series laptop and Chrome stable used for the existing measurements.

**M0. Three spikes, no ABI (kill gates).**

| Spike | Assumption under test | Pass |
|---|---|---|
| a. Browser hand-off | A `VideoDecoder` in a separate worker can feed a device in another worker through a serialized frame and `copyExternalImageToTexture`, while the guest worker blocks between frames | 1080p60 and 2160p60 H.264 for 60 s: at most 0.5% of frames miss their refresh; output-callback-to-copy-issued p95 at most 4 ms; GPU blit time no higher than for a frame decoded in the device's own worker (within 10%) |
| b. wgpu import on macOS | IOSurface planes become `wgpu::Texture`s through `create_texture_from_hal`, pass validation, blit correctly, and are released on `on_submitted_work_done` | pixel match within 1/255 against a CPU conversion for BT.601/709, limited/full; 10 minutes of 1080p60 with no surface reuse artefact |
| c. Codec module | FFmpeg H.264 built as a freestanding module decodes under Wasmer and in Chrome | at least 120 fps at 1080p on one thread under Wasmer (in-guest baseline: 135 fps [linux §4.2]); at least 90 fps in Chrome. Also record VP9 and C-only dav1d at 1080p (informational; answers [linux OQ 6]) |

Failure of (a) changes section 8: decoders move into the device-owning
worker and the JSPI-free claim is withdrawn for decode. Failure of (b) makes
Dawn the first native zero-copy host. Failure of (c) limits class
`WasmModule` to audio.

**M1. Spec, codegen, headless host, conformance suite.** `spec/media.json`,
generated header and bindings, all 43 functions on the headless host
natively and inside the JS host, both test codecs, the script runner.
Exit: every function is used by a manifest program (webgpu's coverage gate
[siblings §4]); `abi_sweep` passes; transcripts are byte-identical between
the native headless host and Chrome.

**M2. Browser host.** WebCodecs backend, media worker, audio page half and
worklet, the three webgpu imports in the JS host, Nauta's in-tab integration.
Exit: a local MSE page serving YouTube's itag 299 + 140 shape (1080p60 H.264,
AAC) for 120 s, and the YouTube watch page for its first 55 s (attestation
stops it at about 60 s [nauta §1.5]): at most 1% dropped frames in steady
state (today about 10% at 480p60 [nauta §1.4]); A/V offset within ±45 ms at
p95 on a flash-and-beep clip; with `guiwait=sync` and no WebGPU, records and
audio still arrive (the JSPI-free claim).

**M3. macOS native host.** VideoToolbox, AudioToolbox, cpal, wgpu blit.
Exit: windowed 1080p60 H.264 + AAC at no more than 18% of one core (today
21-22%, Chrome 14.6% [nauta §1.2]) with 0 dropped frames in steady state;
2160p60 with at most 0.5% dropped; a sleep/wake cycle produces `CodecLost`
and playback resumes within one GOP; the `untrusted` preset passes the same
test.

**M4. Wasm codec modules and the policy matrix, both hosts.** Loader, limits,
the module worker in the browser, class preference and fallback.
Exit: with `decoder_classes = {WasmModule}`: 1080p30 H.264 + AAC at no more
than 1% dropped natively and in Chrome; Safari 18 (no `AudioDecoder`) plays
AAC through a module; a scripted backend failure falls back across classes
only when the config allows it, and the transcript shows the announcement.

**M5. Windows, Linux, plane import, encoders.** MFT and VA-API backends,
`wgpuWasixDeviceImportExternalImagePlanes` on the native hosts, real
encoders. Exit: 1080p60 H.264 + AAC on one Intel and one AMD Windows machine
and one Intel Linux machine at no more than 1% dropped; macOS plane import
brings 1080p60 to no more than 16% of a core; an encode-decode round trip of
the test pattern through each platform encoder.

**M6. Helper process, sandboxed parser front-ends, freeze.** Exit: the
`untrusted` preset decodes in hardware on Windows and Linux through the
helper with added latency of at most 5 ms at p95; a fuzzed stream that kills
the helper yields `CodecLost` and nothing else; an SDL3 audio driver and one
FFmpeg-style player run on the header unchanged. Then `wasmer_media_v0` is
declared grow-only.

---

## 14. Risks and open questions

### 14.1 Risks

| # | Risk | Consequence | Mitigation |
|---|---|---|---|
| R1 | The cross-worker frame hand-off costs frames or a hidden copy in some browser | The browser bar is missed, or decoders must live with the device and depend on the guest's loop | M0a before any ABI work; the fallback is stated |
| R2 | The GPU path depends on JSPI wherever the device lives in the guest's worker; Safari's JSPI status in late 2026 is unknown [siblings OQ 2] | No WebGPU video in such a browser (wasmer-webgpu is already unavailable there) | A separate GPU owner worker removes the dependency; that is a wasmer-webgpu decision outside this design |
| R3 | The `untrusted` default leaves Windows and Linux without hardware decode until M6 | Poor first impression of `wasmer run`; embedders flip to `desktop` without thought | Document the preset in the refusal reason; ship M6 before freezing |
| R4 | VP9/AV1 in Wasm are too slow to matter | Class `WasmModule` covers only H.264 and audio; older Macs and Linux without VA-API cap at H.264 | M0c measures; capability answers steer sites to what works [mse §5.1] |
| R5 | The wgpu hal import chain fails validation or colour | No zero-CPU-copy native path on the default WebGPU host | M0b; Dawn host as the alternative [output-sync OQ 4] |
| R6 | wasmer-webgpu's strict import policy couples releases | A Nauta build with the new imports does not start on an older wasmer-webgpu | Version the pair together; say so in both READMEs |
| R7 | The v0 blit hides YUV from Graphite, and at 2160p an RGBA copy per frame may cost more than expected | Native CPU or GPU target missed until M5 | Measure at M3; plane import is next in line |
| R8 | Browser audio clock quality (stale page-published timestamps, Bluetooth) | A/V drift beyond the M2 target | `Estimated` flag, extrapolation, re-read on device change; measured at M2 |
| R9 | Frame budgets chosen without real pool numbers [prior-art OQ 7] | Stalls or needless copies | Budgets are reported, not assumed; tune per backend from M2 on |
| R10 | Legal: who is the distributor of a codec module [linux OQ 8] | Modules for licensed codecs cannot be published | Publish royalty-free modules only until counsel answers |
| R11 | "Truthful" answers shrink what YouTube is offered compared with a browser that over-claims | Lower resolution than Chrome on the same machine | That is the intended behaviour; expose `reason` so the embedder can explain it |
| R12 | Two cores (native and wasm32-in-SDK) of one Rust crate drift | Host-specific behaviour | The M1 gate requires byte-identical transcripts |

### 14.2 Open questions, each with the experiment that closes it

| # | Question | Experiment |
|---|---|---|
| OQ 1 | Is a `VideoFrame` serialized to another worker still zero-copy for `copyExternalImageToTexture`, in Chrome and Safari 26? [webcodecs OQ 2] | M0a, with GPU timing queries, on macOS and Windows |
| OQ 2 | How long after `Export` does the clone arrive when the guest's worker is suspended, and when it is parked in 8 ms slices? | M0a, histogram of export-to-available |
| OQ 3 | Does Firefox accept `createImageBitmap(VideoFrame)` followed by `copyExternalImageToTexture`, and is it GPU-side? | A 30-line page in Firefox 145 on Windows and macOS |
| OQ 4 | Does the wgpu IOSurface chain validate and sample correctly, and who keeps the surface alive? [apple OQ 4] | M0b |
| OQ 5 | Which VideoToolbox decoders run in the caller's process for an unentitled app? [apple OQ 11] | Decode each codec while sampling the process and the XPC service with `sample`/Instruments; set `isolation` per codec from the result |
| OQ 6 | Can a D3D11-written shareable texture be read on wgpu's D3D12 queue correctly without fences? [windows OQ 5] | Stress test at 60 and 120 fps with a frame counter burnt into the picture; look for stale or torn frames |
| OQ 7 | Do Intel iHD and Mesa accept single-plane R8/GR88 dmabuf imports with the decoder's modifier? [linux OQ 1] | `vaExportSurfaceHandle` + wgpu 30 `texture_from_dmabuf_fd` on both drivers |
| OQ 8 | Do all WebCodecs implementations pass timestamps through unchanged and tolerate 1 µs perturbation of duplicates? | Decode a stream with duplicate and negative timestamps in Chrome, Safari, Firefox; compare outputs |
| OQ 9 | Is parsing in a Wasm front-end fast enough and is parameter validation small enough to trust? (Decides section 2.5.) | Build `cros-codecs`' H.264 and AV1 parsers for wasm32; measure per-frame cost; write the validator and count its lines and fuzz it |
| OQ 10 | Are hardware decoders bit-exact against a software decode for conformant streams on each platform? | Hash `CopyTo` output for the JVT/AV1 conformance vectors, hardware against module |
| OQ 11 | What `maxOpenFrames` can each backend grant without copying? [prior-art OQ 7] | Hold N frames and feed until output stops, per backend |
| OQ 12 | Can the audio worklet read a view on the SDK's shared wasm memory after the memory grows, or does it need a dedicated `SharedArrayBuffer`? | Grow the memory while a worklet reads; the design works either way |
| OQ 13 | Are worker timers and `Atomics.wait` timeouts throttled in hidden tabs? [output-sync OQ 11] | Hidden-tab run with audio playing and silent; log wake jitter |
| OQ 14 | Does a helper process fit Wasmer's embedding model on all three desktops? [linux OQ 9] | Prototype on macOS with an IOSurface Mach port before M6 is scheduled |
| OQ 15 | What do YouTube and TikTok ask of `isTypeSupported` and `decodingInfo` in late 2026, and what do they pick from truthful answers? [mse OQ 1, 2; nauta OQ 10] | Trace the calls from the in-tab guest at M2 |
| OQ 16 | Does the outcome of WebCodecs PR #969 (outputs after `reset()`) change what the JS host must filter? [webcodecs OQ 12] | Re-read before M2 freeze; epochs make either outcome safe |
