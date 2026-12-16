# Judge: ABI quality, house style and evolvability

Date: 2026-11-11. One lens only. Nothing was built or run.

**Citations.** `A §n`, `B §n`, `C §n` are sections of `design-a.md`, `design-b.md`,
`design-c.md` in this directory. Research reports in the parent directory are cited by file
name and section (`siblings §3a`). `GUI/` and `WGPU/` are the sibling checkouts under the
session scratchpad `refs/gui` and `refs/webgpu`. **[V]** means I read the cited line myself
in this session; **[I]** is my inference. A design claim that rests on a research item
tagged [I], or on nothing, is treated as unproven.

---

## 0. Verdict

| Design | Score (0-10, this lens) | One line |
|---|---|---|
| A, codec-first minimal | **7** | The most faithful rendering of the house style and the only one with byte-exact layouts and no blocking data call. Loses points for an input bound a browser host cannot compute, an unbounded prefetch, an admission rule that does not close, and for freezing frame and chunk types without an encoder user. |
| C, security and portability first | **6** | Best oracle discipline and several ideas the final design needs (`configSerial`, "delivered", must-understand encryption, queryable wiring). Loses points for one call that writes guest memory after it returned, an untyped codec handle, a queue bound that does not close, and enum values used as an ordering. |
| B, two tiers from day one | **5** | Serves the four non-browser consumers best and is the most honest about what is unproven. Loses points because tier 2 is one contract over three engines that cannot agree, and because many small ABI points are left open (zero enum values, token reuse, scope versus process, decode before configured). |

**Winner under this lens: A**, as the base to graft onto. It is not acceptable as written:
section 4 lists what it must take from B and C.

What I verified in code rather than trusting the designs:

| Check | Result |
|---|---|
| Status values 0x00-0x0D equal `WGUIStatus` | True for all three [V] `GUI/include/wasmer/gui.h:156-191` |
| Event flag values | gui: `Synthetic = 1`, `Coalesced = 2` [V] `gui.h:1040-1042`. A and B match. C uses `1 = Coalesced` (C §4) |
| Wait reason values 1, 2, 4 | True for all three [V] `gui.h:1022-1032` |
| gui handle generation | 12 bits, wraps with `& GENERATION_MASK`, and the free list is a stack (`free.pop()`), so the slot freed last is reused first [V] `GUI/src/host/table.rs:57, 82, 116-120` |
| gui out-structs | `WGUIInstanceInfo` and `WGUIDisplayInfo` start with `nextInChain` [V] `gui.h:1605-1606, 1633-1634` |
| gui counts unread completions | `MAX_OWED_COMPLETIONS = 256`: "Completions a guest may leave unread before further requests are refused" [V] `GUI/src/host/shared.rs:52-53` |
| gui mailboxes | Side slots beside the queue, drained at poll in a fixed order, and flushed ahead of later records of the same window [V] `GUI/src/host/shared.rs:9-16, 336-358`, `GUI/src/host/sink.rs:432` |
| gui browser park | One call parks a worker at most 8 ms "Parking blocks a browser Worker: no single call holds it for long" [V] `GUI/src/host/instance.rs:30, 198-202` |
| `GuiCtx::event_waker` | Callable from any thread, wakes **every** guest of the context [V] `GUI/src/ctx.rs:279-303` |
| `WGPUStatus` | `Success = 1`, `Error = 2`; 0 is not a value [V] `WGPU/include/webgpu/webgpu.h:902-905` |
| webgpu lenient enum | `instance_feature_name` is in `lenient_enums` [V] `WGPU/spec/abi.json:154-156` (A §6.2 is right) |
| webgpu strict imports | "on a host that predates it the guest fails to instantiate" [V] `WGPU/docs/architecture.md:303-307` |
| Record layouts | I recomputed every record size in the three designs. All are multiples of 8 with no implicit padding and 64-bit fields on 8-byte offsets. The one mismatch is B's `RendererStateChanged`, said to carry "exactly a `WMEDIAClockSnapshot`" (B §4.2) but with another field order than the struct (B §3.8) |

---

## 1. Design A

### 1.1 Strengths

1. **No blocking call except the wait.** `VideoFrameCopyTo` answers `Pending` and a tagged
   `RequestPixels` fetches into host memory (A §2.4 item 2, §3.4). This is gui's clipboard
   pattern [V] `gui.h:2378-2396` and the only read-back shape of the three that respects
   both "the host never keeps a pointer" (siblings §2) and gui's 8 ms park bound.
2. **Layouts are given, not promised.** Offsets for `WMEDIAChunk`, `WMEDIAVideoFrameInfo`,
   `WMEDIAAudioPosition` (A §3.3) and the rule that the info struct is the wire layout
   inside the output record (A §4.1). `abi_check.gen.c` can be written from the text.
3. **The frame-handle generation problem is found and addressed** (A §2.4 item 1). It is
   real: see the table above. B and C copy gui's encoding without noticing.
4. **Owed versus mailbox records** (A §4.2) is the clearest statement of gui's two kinds of
   record, and "an unread output record counts as open" (A §4.3) is the rule that makes
   budgets enforceable.
5. **Decoder budget does not depend on the GPU.** Frames closed by the guest and still read
   by the GPU are capped separately (`max_gpu_pinned_frames`, A §6.4 item 6, §5.7). The
   guest-visible counters therefore depend only on guest calls, which a headless oracle
   can reproduce. B and C charge the decoder until the GPU fence, which makes
   `CodecStalled` timing host-dependent.
6. **One mechanism for interruption** with a synchronous `KeyRequired` from `Decode` before
   the record is read (A §5.5). A guest that polls late still cannot feed garbage.
7. **Reservations are concrete**: numbers, handle type names and the function that adds
   each part (A §2.2). I checked each row against the v0 structs; all but the two in
   flaw A7 are purely additive.
8. **Fault injection in the test codec's own chunk header** (A §9.3): the same guest binary
   drives the same failure on every host, with no host-side script.
9. **Freeze gate with a non-browser consumer, and two spikes before the spec** (A §13).

### 1.2 Flaws

| # | Severity | Flaw | Evidence | Fix |
|---|---|---|---|---|
| A1 | major | The input bound is defined on `queued` = "chunks accepted and not yet output, dropped or discarded" (A §3.3, §5.1), and §4.6 bounds "decoder input" by `inputCapacity` with "occupancy" undefined. A browser host cannot compute that number: `decodeQueueSize` drops when a chunk is handed to the codec, not when its output appears, and outputs match inputs only by timestamp (webcodecs §1.4 [V], §8.3 item 7). A chunk that yields no output and no error is never subtracted, so a bound on `queued` can become a permanent `WouldBlock` | A §3.3 `WMEDIADecoderState.queued`, §4.6 row 1; webcodecs §1.4 | Split as B and C do: `pendingChunks` (accepted, not yet handed to the backend) gates `WouldBlock`; a second, informative count covers what is inside the codec |
| A2 | major | Prefetch is unbounded. After one claim, the media worker posts a clone of every output to the device's worker; a clone of a frame the guest already closed "pins one decoder buffer" until that worker's loop turns (A §8.3). Neither `maxOpen` nor `max_gpu_pinned_frames` counts posted clones, and a guest that parks without suspending never turns the loop | A §8.3 "[I: the prefetch]"; A §6.4 item 6 covers only native GPU references; webcodecs §3.4 (held frames stall the decoder silently) | Take C's explicit `Export(frame, target)` (C §8.4), or count posted clones against the pin cap and stop at the cap |
| A3 | major | "Cannot overflow by admission" (A §4.3) does not close. The bounds are on requests "outstanding" and Configure calls "unanswered". A guest that never polls can call `Drain` on an idle decoder repeatedly: each completes at once, leaves one owed record, and is no longer outstanding. gui bounds **unread** completions [V] `GUI/src/host/shared.rs:52-53` | A §4.3 bullets 2-3 | B's wording: the call is refused "when the instance could not hold its completion" (B §4.4), i.e. the slot is reserved at the call and released at the poll |
| A4 | major | No encoder, no `CreateVideoFrame`, no `CreateAudioData` in v0 (A §2.1). Two of four non-browser consumers are unserved (nauta-consumer §4: "Encoders are first-class"; Implication 14), and the freeze gate's consumers (SDL3 audio plus a cutscene or ffplay-style player, A §13) never pass a frame handle to an encoder. `WMEDIAVideoFrame`, `WMEDIAAudioData` and the budget rule ("returns to its decoder", A §3.4) would freeze with one kind of user | A §2.1, §2.2 row 1, §13 "Freeze gate"; prior-art Implication 20 | Put encoders and the two constructors in the header and the headless host at M1 (as C §2.2 does); add a decode-to-encode loop to the freeze gate |
| A5 | minor | "Out-structs never grow ... no chain", presented as taken from gui (A §2.2). gui's info structs do carry `nextInChain` [V] `gui.h:1605-1606, 1633-1634`. A gives up one of gui's growth channels, and `WMEDIAAudioPosition` (72 bytes) and `WMEDIAAudioOutputInfo` have no spare field | A §2.2 last paragraph, §3.3 | Keep fixed wire structs for what is embedded in records; give `InstanceInfo`, `SupportInfo`, `AudioOutputInfo` a chain as gui does |
| A6 | minor | `Reset` "removes unread records atomically under the queue lock" (A §4.5) while the producer side is "lock-free ... as in gui" (A §9.1). And `header.epoch` is "when the record was produced" (A §4.1): a WebCodecs output that arrives after `reset()` (PR #969 is open, webcodecs §1.2 point 4) is produced after the bump | A §4.1, §4.4 rule 6, §4.5 | B's definition and mechanism: epoch at **submission** of the work, stale output records filtered and closed at poll (B §4.6) |
| A7 | minor | `ChunkEncryption = 0x0003` and `AudioOutputTimebase = 0x0002` are reserved as skippable sTypes (A §2.2). A v0 host would skip the encryption struct and decode ciphertext. What a host does with an unknown `WMEDIAChunkFlags` bit (`Protected = 0x8`) is not stated | A §2.2, §3.2 | Must-understand bit on both (C §2.3 uses `0x80000101`); unknown flag bits are `InvalidArgument` (C §3.5 says so) |
| A8 | minor | `WMEDIA_NO_TIMESTAMP` is defined and never given a meaning (A §3.1). Duplicate timestamps with mixed `DecodeOnly` can pick the wrong frame in the browser host, admitted in A §5.4 | A §3.1, §5.4 | State that timestamps are required and need not be unique; make the browser host's matching rule normative and test it (gate 5) |
| A9 | minor | The same bad chunk is `ChunkDropped` natively and `DecoderInterrupted{DataError}` in a browser (A §5.5 table), with no feature bit. The oracle cannot say which a guest should expect | A §5.5 | B's `DroppedChunkErrors` feature (B §3.3) |
| A10 | minor | The second handle table reduces the wrap, it does not remove it: 20 bits per slot is 2^20 reuses, days of playback for a small pool reused oldest-first. The 4095 live frame and audio-data handles per scope that a 12-bit index allows are not stated as a limit | A §2.4 item 1 | Retire a slot whose generation saturates; state the cap in `MediaLimits` |
| A11 | minor | Answers to `RequestSupport` exist only in the cache (A §3.4). Cache capacity, eviction and key equality (case of the codec string, 0 versus given sizes, chained structs) are undefined | A §3.4 `InstanceGetSupport` row | State a minimum capacity in `InstanceInfo` and exact-bytes equality after normalising the codec string |
| A12 | minor | `GetAudioOutputInfo` and `CreateAudioOutput` answer synchronously, but in a browser the device rate and a rejected `AudioContext` are known only on the page thread, later. No `Pending` path, and no state for "creation failed" (`NoDevice` means the device went away) | A §3.2 `WMEDIAAudioOutputState`, §3.4 | C's rule: actual parameters arrive in the first state record (C §3.9); add a `Failed` state (B §3.7) |
| A13 | minor | Pixels fetched by `RequestPixels` "stay with the handle" (A §3.4) and are charged to no limit | A §3.4, §10.3 | Charge them to `max_frame_bytes` |
| A14 | minor | The copy import returns `WGPUStatus_Error` alike for a dead id, no provider, the pin cap and a failed copy (A §6.2, §6.4 item 6). A guest cannot tell "skip this frame" from "this path does not exist" | A §6.2 | A capability getter on the device (C §6.1) or distinct validation messages |

---

## 2. Design B

### 2.1 Strengths

1. **Serves every non-browser consumer in nauta-consumer §4**: typed encoders with
   `SetRates`, forced key frames, `L1T2`/`L1T3`, `GetDecoderConfig` (B §3.5);
   `CreateVideoFrame` / `CreateAudioData` (B §3.6); `AudioOutputWriteData` so decoded audio
   need not enter the guest (B §3.7).
2. **The admission rule that actually closes**: a call is refused "when the instance could
   not hold its completion" (B §4.4, §4.7).
3. **The right definition of the epoch**: "at submission of the work a record reports", and
   stale output records are filtered and closed at poll (B §4.6).
4. **Host differences are feature bits**: `NonDestructiveDrain`, `TransparentRecovery`,
   `DroppedChunkErrors`, `AudioStartAtTime` (B §3.3). That is the house rule "features are
   asked for, never assumed" applied to semantics.
5. **States what is not promised**: "Across objects only `timestamp` and `sequence` order
   records. Nothing else is promised" (B §4.5).
6. **Lifetime of imported textures departs from the web on purpose and for a C-ABI reason**
   (B §6.3): the consumer holds a reference instead of the texture expiring at close.
7. **Marks its own inferences and gates them**: S5 tests whether a media record wakes a
   parked gui wait (B §13); A and C state the same thing as fact.
8. **Concrete growth proposal for gui**: `PresentTiming` as 16 more bytes on the redraw
   record (B §7.5).
9. `GetCopyLayout` (a synchronous `allocationSize`), `SetWritableThreshold`, an event mask
   as gui has (B §3.3, §3.6, §3.7).

### 2.2 Flaws

| # | Severity | Flaw | Evidence | Fix |
|---|---|---|---|---|
| B1 | blocker | Tier 2 is one contract over three engines: the generic synchronizer, `AVSampleBufferRenderSynchronizer`, and a `<video>` fed by a re-muxer (B §8.4, §9.2). The headless oracle specifies only the first. Points where they cannot agree: `AcquireFrame` is non-blocking and returns the frame for a display interval, but the element backend needs a page-thread `new VideoFrame(video)` per video-frame callback (B §8.4 "a main-thread hop each"); `NotifyAndStall(T)` becomes "never append past T; the element's own `waiting` is the stall"; `droppedVideoFrames` comes from `getVideoPlaybackQuality()`; seek completes on `seeked`. B's own risks 1 and 5 say this is unproven | B §8.4, §14 risks 1, 5; prior-art Implication 16 and §14 mistake 20 | Do not put tier 2 in the surface that freezes. Reserve it as A and C do, or ship it as a separately versioned feature family with its own conformance suite per backend |
| B2 | major | The external-image token is a guessable `uint64_t` in "a registry of the guest's process" (B §6.1) while handles live in a table "per `MediaScope` (a command and what it spawns)" (B §3.1). The two units differ (siblings §2 table, Open question 5). Reuse of a token value after close is not excluded, so a stale token can name another frame. `ExternalImageProvider::open(process: ProcessKey, token)` (B §6.4) makes wasmer-media compute wasmer-webgpu's process key | B §3.1, §6.1, §6.4; the precedent it cites is an unguessable name, siblings §6 [V there] | 128-bit unguessable ids (A §6.1, C §6.1); no process key crosses crates |
| B3 | major | Frame handles use gui's encoding and "a stale handle is `InvalidHandle`, never another object" (B §3.1, §4.6). With a 12-bit generation and a stack free list, a slot reused 60 times a second wraps in 68 s [V] `GUI/src/host/table.rs:82, 116-120` | B §4.6 | A §2.4 item 1, plus flaw A10's fix |
| B4 | major | `VideoFrameCopyTo` blocks while another worker writes into the guest's memory (B §3.6, §8.2). (a) The park lasts as long as a promise takes; gui bounds a browser park to 8 ms because it blocks the worker [V] `GUI/src/host/instance.rs:198-202`. (b) The media worker must hold the guest's own memory, not the SDK's, and see it after growth [I, not in the research]. (c) A kill or scope close during the park leaves a write in flight. The cited support, that gui has two blocking imports, is the wait itself and one-time window creation (siblings §3a) | B §3.6 last paragraph, §8.2 | A's `Pending` plus `RequestPixels` |
| B5 | major | The zero value of enums in guest-written structs is undefined. Every enum starts at 1 (`HardwarePreference`, `OutputRequest`, `AudioLatencyHint`, `AudioCategory`, `BitrateMode`, `LayerFit`, `LayerCommit` ...) yet copy options use `format = 0` for "the frame's own" (B §3.6). A zeroed descriptor is `InvalidArgument` on one host and the default on another. gui uses 0 for None/Unknown [V] `gui.h:300, 316, 348, 398` | B §3.2-§3.8 | 0 is the default of every enum a guest writes |
| B6 | major | Between `Configure` and its `CodecConfigured`, is `Decode` accepted or `InvalidState`? What happens to chunks queued behind a `Configure` that fails? There is no configuration serial, so with two Configures in flight neither records nor outputs can be attributed except by counting | B §3.4 table, §5.3 | C §3.5: state becomes Configured with `KeyRequired` at once, `Configure` returns `configSerial`, outputs carry it |
| B7 | major | What freezes: 92 functions and 22 record types, plus a layer contract that needs a composition tree owned by wasmer-gui and a new `SurfaceTarget` in wasmer-webgpu (B §11.3). Three repositories must then move together, one of them with a strict import policy. The freeze consumers (FFmpeg hwaccel and an SDL3 audio driver, B §13 M7) exercise none of tier 2 | B §3.9, §11.3, §13 | Same as B1 |
| B8 | minor | "Delivered" means "queued or polled" in B §4.4 and "polled" where `Reset` withdraws unread records and `Destroy` keeps "frames already delivered" (B §3.4, §5.2) | as cited | C's definition: delivered when `PollEvents` copies the record out (C §4.3) |
| B9 | minor | Mailbox records sit "at the position of their latest update [I]" (B §4.5). That breaks B's own promise that `CodecStalled` "is already queued" before the dequeue record, and is not what gui does (table in §0) | B §4.4 rule 2, §4.5 | Before any later record of the same object |
| B10 | minor | `GetSupport` answering `Pending` starts a probe as a side effect (B §3.3). Distinct codec strings give unbounded probes and an unbounded cache | B §3.3 table | Explicit request only (A, C), bounded |
| B11 | minor | An `EncodedChunkOutput` record and `TakeChunk` are paired only by order (B §3.5). Metadata is in the record, bytes in the take; two guest threads, or a `Reset` between poll and take, mis-pair them | B §3.5 | One call that returns info and bytes (C's `ReadChunk`), or a chunk handle (A §2.2) |
| B12 | minor | House-style slips: no chain on `WMEDIALayerGeometry`, `WMEDIAEncoderRates`, `WMEDIARendererAudioOptions`, `WMEDIAAudioCopyOptions`; encoder creation takes label arguments, decoder creation a descriptor; `const` chain pointers where gui's are not; `Flipped = 0x80` exists only in a field note while the struct has `WMEDIABool flip`; `RendererStateChanged` versus `WMEDIAClockSnapshot` field order | B §3.5-§3.8, §4.2 | Mechanical |
| B13 | minor | `ChunkEncryption = 0x0001` is skippable (same as A7) | B §2.2 | Must-understand |
| B14 | minor | A backing counts against the decoder "until ... the GPU has finished with it" (B §5.8). `heldOutputs` in every output record and the moment of `CodecStalled` then depend on GPU fence timing, so transcripts differ between hosts | B §4.2, §5.8 | A's separate cap |
| B15 | minor | "A host may implement the order by sorting on `timestamp`" (B §5.1) makes output order host-dependent for streams whose timestamps disagree with picture order; A promises codec order (A §5.1) | B §5.1 | Pick one and say what the guest owes |

---

## 3. Design C

### 3.1 Strengths

1. **`configSerial` returned by `Configure` and carried by outputs** (C §3.5, §4.1). It
   removes the counting that A and B leave to the guest.
2. **"Delivered" is defined**: a frame belongs to the host until `PollEvents` copies its
   record out (C §4.3). Every close-versus-event race is decided by that one sentence.
3. **Encryption is a must-understand chained struct** and unknown chunk flags are
   `InvalidArgument` (C §2.3, §3.5).
4. **Embedder wiring is queryable**: `WMEDIAInstanceInfo.flags` says whether the clock is
   the WASI monotonic clock and whether records also wake `wguiInstanceWaitEvents`
   (C §3.3). In A and B a guest cannot know whether the embedder plugged the waker in.
5. **`Export(frame, target)` names the device** (C §3.7, §8.4). It answers prior-art
   Implication 11 ("the import call must name the device") and tells the browser host when
   and where to send the clone, which A replaces with a heuristic.
6. **The headless host is an oracle by construction**: test codec built twice (native and
   as a Wasm module), a transcript gate "byte-identical between the native headless host
   and Chrome" (C §9.5, §13 M1).
7. **Encoders in v0 at a cost of 7 functions**, with `ReadChunk` returning info and bytes in
   one call (C §3.6).
8. **Capability answers have a reason, tri-states and a generation**, and five normative
   truth rules (C §3.4).
9. **A reserved argument instead of a reserved function**: `hostTime` on `SetPlaying` must
   be 0 until `AudioStartAtTime` (C §3.9). Cheap and grow-only.
10. **The audio position semantics are spelled out** where the research left them open
    (`LatencyUnknown`, "may lie slightly in the future", C §7.3; output-sync Open
    question 10).
11. "A host with media disabled still serves the module, all stubs" (C §3.1): the logical
    end of `Unimplemented = 0`. It is a change to the SDK, so it is an owner decision.

### 3.2 Flaws

| # | Severity | Flaw | Evidence | Fix |
|---|---|---|---|---|
| C1 | blocker | `wmediaVideoFrameCopyTo` "gives up after its copy timeout and returns `Error`" (C §3.7) while the browser's `copyTo` promise is writing "straight into the guest's shared memory" (C §3.7, §8.2). The write then lands after the import returned, in a buffer the guest may have reused. That breaks "it never keeps a pointer" (siblings §2 [V there]), the rule the design invokes to justify blocking. Flaw B4 (a), (b) apply as well | C §3.7 comment and closing paragraph | A's `Pending` plus `RequestPixels` into host memory |
| C2 | major | One `WMEDIACodec` handle for four kinds (C §3.5). It departs from typed handles, a converged point and gui's practice [V] `gui.h:118-138`. The C compiler no longer rejects `Decode` on an encoder; "wrong kind" and "stale" are both `InvalidHandle`; `WMEDIACodecState.openFrames` means frames, PCM blocks or unread chunks by kind; the generated `CodecApi` trait mixes four objects | C §3.5 last paragraph | Four typedefs. The host may still share one implementation |
| C3 | major | The queue bound does not close. `Configure` is not admission-limited and each call owes a `CodecConfigured` or `CodecError`; "at most one unread ... per configuration ... the guest itself caused" (C §4.4) is unbounded for a guest that does not poll. `AudioOutputStateChanged` is "queued". Checking `max_pending_events` "when objects are created" cannot account for per-call records | C §4.1, §4.4 | B's reserve-at-call rule |
| C4 | major | Frame handles on gui's 12-bit generation (C §3.1), as B3 | C §3.1 | as B3 |
| C5 | major | The encoder has no live rate change: only `Configure`, which "first drains the old configuration" and then requires a key frame (C §3.5). A conferencing sender changes bitrate several times a second (nauta-consumer §4; prior-art Implication 20: "without a drain"). Also: no `AudioData` info or clone call, no cookie on `AudioDataOutput` or `EncodeAudio`, and `VideoFrameGetInfo` does not return the cookie (it is only in the record) | C §3.6, §3.7, §3.8, §4.1 | B §3.5 `SetRates`; add `AudioDataGetInfo`; put the cookie in the info structs |
| C6 | major | `PreferIsolated`: "order by `WMEDIAIsolation` value, lowest first" (C §3.2). Enum numbers become an ordering contract: `Unknown = 0` ranks as the most isolated, and no level can ever be inserted between two others | C §3.2 | An explicit rank, or drop the preference and let the guest pass `allowedClasses` |
| C7 | minor | `WMEDIA_MAX_EVENT_SIZE = 1024` (C §3.2). It is the minimum poll buffer compiled into every guest, so it can never rise in v0; gui's is 8192 [V] `gui.h:65`, and A notes one buffer could serve both | C §3.2 | 8192 |
| C8 | minor | Values that differ from gui for no stated reason: event flag `1 = Coalesced` (gui: 1 Synthetic, 2 Coalesced); epoch "when the record was queued" (as A6) | C §4 | Match gui; B's epoch |
| C9 | minor | `displayWidth`, `displayHeight` "after aspect ratio, before rotation" (C §3.7). WebCodecs: "after applying rotation and aspect ratio adjustments" (webcodecs §3.1 [V there]); A and B follow WebCodecs | C §3.7 | Follow WebCodecs |
| C10 | minor | `Flush` reduces `framesWritten` (C §3.9, §7.3). A counter that goes backwards races with a second guest thread reading the position or anchoring on it; A and B keep it monotonic and return the dropped count | C §3.9 | Monotonic |
| C11 | minor | Each `Export` mints an id and posts a clone; exports per handle are unbounded. Three webgpu imports and a reverse lookup (`external_image_target`) all sit behind the strict import policy, so the "all stubs" promise stops at the webgpu seam (C §6.4 item 1 says so) | C §6.1, §6.2, §8.4 | One live export per (handle, target); see decision D5 |
| C12 | minor | Numbers inside the contract with no source: 30 consecutive drops become `CodecError` (carried over from Nauta's device), 1 µs timestamp perturbation, "older than 50 ms" for `Estimated`. `ChunksDropped` versus `CodecLost{DecodeError}` is host-dependent with no feature bit (as A9) | C §5.5, §5.6, §7.3 | Make them host limits reported in `CodecConfigured`, or drop them |
| C13 | minor | `isolation` is promised truthful, but which VideoToolbox decoders run in the caller's process is unknown (C §14 OQ 5; apple Open question 11). The ABI would report `OutOfProcess` on a guess | C §9.3 row 1 | `Unknown` until measured, as the design's own rule 2 requires |

---

## 4. What the final design must contain

### 4.1 From A (the base)

1. No blocking data call: `CopyTo` with `Pending`, tagged `RequestPixels`, and a
   `VideoFrameCopyToSync` feature (A §2.4 item 2, §3.2).
2. Byte-exact struct and record layouts in the spec text, with the info struct as the wire
   layout of the output record (A §3.3, §4.1).
3. A separate table for frame and audio-data handles with a wide generation (A §2.4
   item 1), plus "a slot whose generation saturates is retired" (flaw A10).
4. Owed and mailbox records; unread output records count as open; the queue sized from
   limits (A §4.2, §4.3), with B's reserve-at-call rule.
5. The decoder budget counts guest handles and unread records only; GPU-only pins have
   their own cap (A §5.7, §6.4).
6. `Decode` answers `KeyRequired` synchronously after an interruption (A §5.5).
7. Fault injection in the test codec's chunk header (A §9.3).
8. `applicationId` in the instance descriptor; `GestureRequired` in the output info.
9. The two spikes before the spec, and the freeze gate (A §13).

### 4.2 From B

1. Typed encoder objects with `SetRates`, per-frame options and `GetDecoderConfig`;
   `CreateVideoFrame`, `CreateAudioData`; `AudioOutputWriteData` (B §3.5-§3.7).
2. The completion slot is reserved when the call is accepted (B §4.4, §4.7).
3. Epoch = epoch at submission; stale output records are filtered and their handles closed
   at poll (B §4.6).
4. Feature bits for semantics that differ by host: `DroppedChunkErrors`,
   `NonDestructiveDrain`, `TransparentRecovery`, `AudioStartAtTime` (B §3.3).
5. "Across objects only `timestamp` and `sequence` order records" (B §4.5).
6. Imported textures hold their backing; nothing expires at close (B §6.3).
7. `GetCopyLayout`, `SetWritableThreshold`, the event mask (B §3.3, §3.6, §3.7).
8. `decodeTimestamp` and `Discontinuity` on the chunk, or their slots reserved, so a later
   renderer takes the same struct (B §3.2).
9. The `PresentTiming` proposal for gui (B §7.5).

### 4.3 From C

1. `Configure` returns `configSerial`; outputs and `CodecConfigured` carry it (C §3.5).
2. The definition of "delivered" (C §4.3).
3. `ChunkEncryption` with the must-understand bit; unknown flags are `InvalidArgument`
   (C §2.3, §3.5).
4. `InstanceInfo.flags` for the clock and the gui wake wiring; `capabilityGeneration`
   (C §3.3).
5. `Export(frame, target)` with truthful `exportPaths`, limited to one live export per
   handle and target (C §3.7, §8.4).
6. Support answers with `reason`, tri-state `smooth` and `powerEfficient`, and the truth
   rules (C §3.4).
7. The headless test codec built twice and the byte-identical transcript gate (C §9.5).
8. Reserved arguments (C §3.9 `hostTime`).
9. The promise after `WouldBlock` in C's wording: one of Writable, Stalled, Lost or Error
   follows with no further call (C §4.4).
10. Position semantics as written in C §7.3, except the rewinding `framesWritten`.

### 4.4 Left unspecified by all three (two hosts would diverge)

| # | Gap | Why it matters |
|---|---|---|
| U1 | Which records may still name a handle after `Destroy` returns | Only A says unread records are removed and drains complete `Cancelled` (A §3.4). gui delivers `Cancelled` completions for destroyed windows [V] `gui.h:2285-2288`. State: only `RequestCompleted{Cancelled}` may follow |
| U2 | Timestamp uniqueness | Three different [I] schemes for duplicates in the browser host: A admits a wrong pick (§5.4), B uses a FIFO per timestamp (§5.4), C perturbs by 1 µs (§5.5). The oracle needs one rule |
| U3 | The guaranteed minimum of open frames (A 4, B 4, C 2) | A browser does not expose its pool and stalls without an event (webcodecs §3.4); real numbers per backend are unknown (prior-art Open question 7). In the browser host the "stated" budget is a guess |
| U4 | One instance per waiting thread | An instance queue polled from two threads gives each record to one of them (B §5.9). An SDL3 audio thread and a decode loop must use two instances; A and C default `max_instances` to 4 |
| U5 | Out-values on statuses other than `Success` | gui: "written only on Success, unless a status says otherwise" [V] `gui.h:156`. C's `Decode(..., pendingChunks)` on `WouldBlock`, B's `AcquireFrame` on `WouldBlock` are not stated |
| U6 | Statuses added to gui's list | A and C use 0x0E-0x10, B uses 0x0E-0x11 in another order. If gui adds 0x0E next, "identical to `WGUIStatus`" is false from that day. Start media-specific statuses at a distant value (for example 0x100) [I] |
| U7 | `hostKind` values | All three use Native 1, Browser 2, Headless 3; gui has Headless 1, Desktop 2, Browser 3 [V] `gui.h:300-310` |
| U8 | The gui waker wakes every guest of the context | [V] `GUI/src/ctx.rs:285-286`. At roughly 100 media records a second, every other guest of the context wakes for nothing. A scope-level waker in gui is needed [I] |
| U9 | Kill while suspended in the webgpu copy import, waiting for a frame from a closed media scope | Only C mentions the kill flag there (C §8.4 step 3) |
| U10 | Conformance determinism | Coalescing and the interleaving of records of different objects depend on timing. Only stepped scripts make transcripts repeatable (siblings §4). None of the designs says the headless decoder advances only on a step |
| U11 | Asynchronous device facts behind synchronous getters in the browser | See flaw A12; B and C have the same getters |

---

## 5. Contradictions with the research or the code

1. **A §2.2**: "out-structs never grow", listed under "Growth rules ... all taken from
   wasmer-gui". gui's out-structs carry a chain [V] `gui.h:1605-1606, 1633-1634`. B and C
   also drop the chain, without claiming gui as the source.
2. **A §4.4 rule 7 and C §4.2 rule 7**: a mailbox record keeps "the queue position of its
   first unread value", "as in gui [siblings §3a]". siblings §3a does not state a position,
   and gui keeps mailboxes beside the queue [V] `GUI/src/host/shared.rs:336-358`. **B §4.5**
   ("latest update") is marked [I] and disagrees with what gui does.
3. **B §4.6 and C §3.1**: gui's handle encoding guarantees a stale frame handle is never
   another object. Not at 60 allocations a second [V] `GUI/src/host/table.rs:82, 116-120`.
4. **B §3.6 and C §3.7**: a blocking `CopyTo` is "bounded" and "costs nothing". Natively
   plausible [I]; in a browser `copyTo` is a promise whose resolution order is not
   guaranteed (webcodecs §3.3 [V there]) and gui limits a worker park to 8 ms [V]. C's
   timeout contradicts siblings §2 outright (flaw C1).
5. **A §8.3 and C §8.2** state as fact that a host-owned worker can run the SDK module and
   wake a parked guest. The research has it as inference (prior-art §15a "[I] that it
   transfers to media"; siblings Implication 11 "a hybrid is likely"). B gates it (S5).
6. **A §3.3, §4.6**: `queued` as "not yet output" contradicts what a browser can observe
   (webcodecs §1.4 [V there]).
7. **A §5.7, B §5.8, C §5.4**: a host-guaranteed minimum of open frames. Unsupported for
   the browser host (webcodecs §3.4; prior-art Open question 7).
8. **C §3.7**: `displayWidth` "before rotation" contradicts webcodecs §3.1.
9. **C §3.2 and §4**: "identical to `WGUIStatus`" holds for statuses; the event flag does
   not match gui [V] `gui.h:1040-1042`.
10. **B §6.1**: the token "is a number, not an unguessable string" because "the registry is
    per guest process". output-sync §3.3 does recommend a `uint64_t` token and a
    per-process registry, so B follows one report; siblings §2 and Open questions 4-5 warn
    that scope and process are different units and B asserts both (flaw B2).
11. **A §2.3** rejects a null audio output on a host without a device. nauta-consumer §4
    (headless automation) asks that "a null AudioOut still advances its clock". C offers it
    as a flagged policy (C §3.9 `NullSink`); B gives it to the headless host only.
12. **C §3.1**: media disabled means all stubs. This contradicts siblings §5 ("fails to
    start because its imports are missing") knowingly; see decision D7.
13. **B §4.2**: `RendererStateChanged` "carries exactly a `WMEDIAClockSnapshot`". False at
    the byte level: the record and the struct (B §3.8) order their fields differently
    (table in §0). An internal contradiction, not one with the research.

---

## 6. Decisions only the owner can make

| # | Question | Options |
|---|---|---|
| D1 | Are encoders and the frame constructors in the v0 header? | (a) Yes, in the header and headless host from M1, real backends later (C; my recommendation). (b) Reserved by name only (A). (c) Yes, with full WebCodecs parity (B) |
| D2 | Is the host-owned renderer and layer tier in the surface that freezes? | (a) Reserved, built after v0 freezes (A, C). (b) In v0 (B). (c) A separate import module or feature family with its own freeze |
| D3 | Typed codec handles or one `WMEDIACodec`? | (a) Four typedefs (A, B; house style). (b) One handle with a kind (C; fewer functions) |
| D4 | Shape of `VideoFrameCopyTo` | (a) `Pending` plus tagged request, pixels staged in host memory (A). (b) Blocking, written into guest memory by another thread (B, C) |
| D5 | The wasmer-webgpu seam and its strict import policy | (a) Keep strict; release the pair together (A, C). (b) wasmer-webgpu stubs unknown `wgpuWasix*` imports that return `WGPUStatus` to 0, which is not a status value [V] `webgpu.h:902-905` [I: mine]. (c) A separate lenient module `wasmer_webgpu_ext_v0` (B risk 16) |
| D6 | How a frame is named to wasmer-webgpu | (a) 128-bit id in every output record (A). (b) 128-bit id per `Export` call, bound to a device target that wasmer-webgpu mints (C). (c) `uint64_t` token in a per-process registry (B) |
| D7 | A host with media not enabled | (a) Serves the module as all stubs (C). (b) The guest fails to start, as with gui and webgpu today (siblings §5) |
| D8 | A null audio output | (a) Never; the feature is absent (A). (b) Headless host only (B). (c) An embedder policy, flagged `NullSink` in the info and position (C) |
| D9 | The default embedder policy | (a) Permissive: OS decoders allowed (A, B). (b) `untrusted`: no in-process platform decoder on Windows and Linux until a helper exists (C) |
| D10 | Does the header name code class and isolation, or only hardware/software/unknown? | (a) Class and isolation in answers and config (C). (b) Support class only (A, B) |
| D11 | The freeze | Which consumers must run unchanged before `wasmer_media_v0` is grow-only: Nauta plus (a) an SDL3 audio driver and a player (A), (b) an FFmpeg hwaccel and an SDL3 audio driver (B), (c) those plus a decode-to-encode loop (my recommendation) |
| D12 | One wait | (a) Embedder-wired waker into gui, made queryable (C). (b) Implement gui's reserved `EventFd` in gui and media together now (siblings Open question 10). Either way, ask gui for a scope-level waker (U8) |
| D13 | Status numbers after 0x0D | (a) Continue at 0x0E (all three). (b) Start media's own at a distant value so gui's list can grow in step |
| D14 | `framesWritten` across a flush | (a) Monotonic, dropped count returned (A, B). (b) Reduced by the dropped count (C) |

---

## 7. Gating experiments, in order

Each gate decides something that would otherwise be frozen into a struct or a signature.

1. **A worker that runs the SDK module and no guest; a record written there wakes a guest
   parked in `wmediaInstanceWaitEvents` and one parked in `wguiInstanceWaitEvents`, without
   JSPI.** Decides the browser architecture of all three designs and whether C's
   `InstanceInfo` wake flag can be promised. (A G0 "also proves", B S5, C M0a.) If it
   fails, events need JSPI and the "no JSPI for decode and audio" claim is withdrawn.
2. **The cross-worker frame hop**: `VideoDecoder` in one worker, serialized frame to the
   device's worker, suspended copy import; cost at 1080p60 and 2160p60, and the time from
   export to arrival when the guest parks in 8 ms slices. Decides D6 (eager id, explicit
   export, or decode beside the device) before the webgpu import signature is fixed.
   (A G0, B S3, C M0a.)
3. **Spec, codegen and a headless host natively and in Chrome, with**: identical
   transcripts under stepped scripts; a property test in which the guest never polls and
   every producer is driven at its limit (A risk 9); the loom model of the wait;
   `newer.c`; `abi_sweep`. Decides whether admission control can replace `EventsLost`.
4. **Real frame budgets**: hold frames until output stops on VideoToolbox, a decoder MFT,
   VA-API, Chrome and Safari. Decides whether `maxOpen` is a guarantee or advice (U3).
5. **Browser codec semantics the contract leans on**: 100 seeks with `reset()` then
   `configure()`; a stream with duplicate and negative timestamps and mixed decode-only
   chunks in Chrome, Safari and Firefox. Decides whether "Reset keeps the configuration",
   `DecodeOnly` and the cookie are portable or feature-gated (U2).
6. **The browser audio position**: worklet counters plus page-published
   `getOutputTimestamp`, wired and Bluetooth, tab hidden. Decides whether `Estimated` is
   the normal case and the fields of `WMEDIAAudioPosition`. (A G1.)
7. **Read-back**: staged two-step against a direct blocking write, including a guest
   memory that grows while another worker holds a view of it. Decides D4.
8. **Three small ports against the headless host and one real host before the freeze**: an
   SDL3 audio driver (its audio thread on its own instance), an FFmpeg-style decoder
   wrapper with `send`/`receive` over `WouldBlock` and records, and a decode-to-encode
   loop by handle. Decides D1, D11 and U4.
9. **The wgpu Metal IOSurface chain** (A M4, B S4, C M0b). Decides the shape of the
   reserved plane import, not of v0.
10. Only if D2 is (b) or (c): B's S1 (element pipeline) and S2 (macOS layer).
