# wasmer-media panel: judgement under the risk lens

Date: 2026-11-11. Lens: security, licensing, failure modes, site reality. Other
lenses are judged elsewhere. Nothing was built or run; every finding below is
from reading the three designs, the nine research reports and the sibling
checkouts.

**Citations.** `A §n`, `B §n`, `C §n` are sections of `design-a.md`,
`design-b.md`, `design-c.md` in this directory, with `:line` where a line
matters. Research reports are cited by file name and section (`linux` =
`linux-android-software.md`, `mse` = `mse-eme-sites.md`, `nauta` =
`nauta-consumer.md`, `out` = `output-sync.md`). `GUI/`, `WGPU/` are the
sibling checkouts under the session scratchpad `refs/`. **[I]** marks my own
inference. [V]/[I] after a research citation repeats the report's own tag.

## 0. Verdict

| Design | Score (0-10) | One line |
|---|---|---|
| A, codec-first minimal | **7** | Smallest attack surface and the fewest unproven assumptions; three real holes (unbudgeted prefetched frames, permissive default policy, undefined capability-cache misses) and no answer for playback speed |
| C, security first | **6** | Best embedder policy model and best token; but its default preset rests on isolation facts the research tags unverified, it has one memory-corruption-class flaw, one cross-tenant poisoning rule, and the largest amount of v0 work that no site needs |
| B, two tiers | **5** | Most honest about what a guest-driven pipeline cannot do, and the only design that designs the reserved tier; but v0 freezes 92 functions on two unproven spikes, weakens the frame token, and plays no additional site in the walk until those spikes pass |

Winner under this lens: **A as the base**, with C's policy model and token and
B's budget accounting grafted in (section 5).

No design can play a Netflix-class site in v0. None plays YouTube above 1080p
except through AV1 in fMP4 on hosts with an AV1 decoder, until the guest gains
a WebM demuxer for VP9 and Opus (mse §5.1 [I]). Neither is an ABI matter.

Three findings apply to all three designs and are the most important in this
file:

1. **Nobody says where audio bitstreams are parsed.** Every "where is the
   bitstream parsed" table covers video only (A §9.2, B §9.3, C §9.3).
   AAC, Opus, FLAC and MP3 from a web page go to `AudioConverter` or the MF AAC
   transform. Firefox gives Apple-media and WMF audio decoding their own
   sandboxed utility processes (linux §6.2 [V]), which is evidence that those
   libraries decode in the caller's process [I]. This breaks C's `untrusted`
   preset outright (section 3).
2. **The synchronous capability answer for a query the cache has not seen is
   undefined.** YouTube chooses formats from `isTypeSupported` and
   `canPlayType`, with extra parameters such as `framerate=60` (mse §5.1 [V]),
   and what it sends in 2026 is unknown (mse Open question 1). All three
   answer `Pending` on a miss. A wrong first answer steers the whole session.
3. **Decoder-internal memory and decode throughput are unbounded.** The limits
   count frames handed out (A :1512-1526, B :2080-2095, C :1672-1689). They do
   not count reference pictures inside the decoder. With the defaults, 16
   decoders at 8192x8192 NV12 (96 MiB a picture) and a 16-picture DPB is about
   24 GiB of GPU memory the guest never "holds" [I, arithmetic]. No design caps
   pixels decoded per second either, so one guest can saturate the machine's
   decode engine for every other application.

---

## 1. Design A: codec-first minimal

### 1.1 Where bytes are parsed, and what a malicious guest gains

| Question | Answer in A | Assessment |
|---|---|---|
| Video parsing | Config records in host Rust; slice data in VideoToolbox's XPC service "for most decoders"; MFT and VA-API drivers in the host process (A :1425-1427) | Honest for Windows and Linux. "Most" is unsupported: apple §9 says which decoders run in the caller's process "was not determined" [I] |
| Audio parsing | not stated | cross-cutting finding 1 |
| Default policy | `hardware_decoders = true`, `os_software_decoders = true` on every OS (A :1503-1504) | In-process vendor parsers are on by default on Windows and Linux. linux §6.4 puts that "behind an embedder switch"; A provides the switch but defaults it open |
| Software in the host | off by default, cargo features (A :1482-1484) | correct per linux §8 item 14 |
| Decoders | 16, 8 hardware sessions (A :1514-1515) | counts enforceable; see finding 3 |
| Frames | `maxOpen` stated by the host and decoupled from the platform pool by a copy (A :941-945); unread records count as open (A :733-734) | best of the three: no pool-size leak (webcodecs §3.4 notes held frames "can reveal hardware or driver buffer pool sizes"), no silent stall |
| GPU memory | frames pinned only by the GPU are capped at 8, then the copy fails (A :1045-1048) | the only design where a stalled GPU cannot exhaust decoder memory (Safari stalled 26.9 s after wake, nauta §5.6 [V]) |
| Audio | 8 outputs, 2 s ring, gain 0-1 (A :1516, :1524) | bounded |
| Frame token | 128 random bits per handle, dies with the handle (A :959-966, :970-972) | sound bearer capability, same strength as the surface selector (siblings §6 [V]) |
| Timing | nothing beyond the WASI monotonic clock the guest already has | no new channel [I] |

### 1.2 Strengths

- **Catches a real defect in a converged point.** gui's table is 12 bits of
  generation over a LIFO free list (`GUI/src/host/table.rs:55-57, 82-83,
  118-119`, read for this judgement). A slot reused 60 times a second wraps in
  4096 / 60 = 68 s, after which a stale frame handle names a live frame. A
  gives frames a 20-bit generation (A :154-159). B and C inherit the defect.
- **`CopyTo` never writes guest memory outside a call and never blocks**
  (A :160-165). This is the only shape without C's late-write hazard.
- **Default binary contains no codec source** and answers `None` honestly
  (A :1488-1493). No pool licence question arises from the host itself.
- **Fail-fast order is right**: two one-week spikes on the two riskiest
  browser assumptions before any spec (A :1655-1679).
- Reserves instead of building: no tier 2, no modules, no encoders. Nothing in
  A's v0 lacks a milestone.

### 1.3 Flaws

| # | Sev | Flaw | Evidence | Fix |
|---|---|---|---|---|
| A1 | major | **Prefetched frame clones are outside every budget.** After the first claim the media worker posts a clone of every new output to the device worker; a clone "pins one decoder buffer" until that worker's next turn (A :1328-1334). A device worker that is the guest's own and is parked accumulates clones without limit. The browser decoder then stalls with nothing reported, which breaks A's own invariant "a decoder is never stalled silently" (A :804-805) | webcodecs §3.4: an unclosed frame stalls the decoder with no event [V] | Count every posted clone against `maxOpen` until the device worker acknowledges or closes it (B §5.8, C §8.4 step 4 both do) |
| A2 | major | **Permissive default on Windows and Linux.** Untrusted bitstreams reach Microsoft, vendor and VA-API parsers in the embedder's process unless the embedder turns them off. A names this as risk 11 and leaves it open | linux §6.3 option B "weak"; linux §8 item 16 | Policy presets as in C §10.4; cargo `default = []` builds headless only; the CLI flag enables OS backends |
| A3 | major | **Capability-cache key and miss behaviour undefined.** `GetSupport` answers `Pending` until a request; the integration warms "the table of types" once (A :649-650, :1600). A query with an unseen size or frame rate is a miss inside a synchronous `isTypeSupported` | mse §5.1 [V]; nauta §5.7 [V] "players pick what is advertised" | State the match rule: after warm-up a query matches the probed entry with the same codec string and the smallest probed size and rate that cover it; `Pending` only for an unseen codec string. Gate 1 in section 7 |
| A4 | major | **No time stretch.** Rate other than 1.0 with pitch preserved is left to the guest (A :1168-1171). YouTube's speed control and Twitch's catch-up need it (mse §5.3 item 6) and WebCore has no portable stretcher of its own [I] | mse Implication 6 | Keep it out of the frozen ABI but make it a tracked guest deliverable, or build the reserved `AudioOutputTimeStretch` before the browser milestone |
| A5 | minor | **Eager re-creation after reclaim.** Host action for `Reclaimed` is "new `VideoDecoder`, `configure(saved)`" (A :900). In a hidden tab any background decoder may be reclaimed again (webcodecs §1.9 [V]), so the host can loop create and lose | webcodecs §1.9 | Re-create lazily at the next key chunk (C :1060-1061) |
| A6 | minor | **No per-codec policy.** Policy is six booleans by class (A :1502-1509). An embedder cannot switch one codec off after a parser CVE | linux §8 item 16 | C's `codecs: CodecFilter` |
| A7 | minor | **`applicationId` is guest-supplied and "names audio streams to the system mixer"** (A :380). A guest can label its stream as another application [I] | | Embedder sets the name |
| A8 | minor | **`ChunkEncryption` sType `0x0003` lacks the must-understand bit** (A :121). A host that does not know it skips it and decodes ciphertext | siblings §2 chain rule | C's `0x80000101` |
| A9 | minor | **Reserved renderer cannot be fed from the frozen chunk.** `WMEDIAChunk` has no decode timestamp (A :419-427); mse §6.2 step 2 lists "PTS, DTS, duration" for enqueue | mse §6.2 | Reserve a chained struct now, or add the field (B :336) |
| A10 | minor | **Milestone exit that the research does not support.** "Firefox desktop: plays through the readback fallback" (A :1703) presupposes wasmer-webgpu runs in Firefox; its browser tests are Chrome only and it requires JSPI (siblings §3b, §4) | | Drop the Firefox criterion or gate it on a JSPI check |
| A11 | minor | **Browser kill path unspecified.** Scope close is described for the native host only (A :1412-1414). The media worker must close decoders and frames explicitly, not be terminated with them open | webcodecs Implication 4 | Specify it; add to `killed.c` in Chrome |
| A12 | minor | Encoders are reserved by name only, though the brief says "decode and encode". No site in the walk needs them, so this is correct under this lens; it is an owner decision (section 6) | nauta §1.5 | |

### 1.4 Score: 7

---

## 2. Design B: two tiers from day one

### 2.1 Where bytes are parsed, and what a malicious guest gains

| Question | Answer in B | Assessment |
|---|---|---|
| Video parsing | Table with an isolation column that says "weak" for MFT and "weak to medium" for DXVA and VA-API (B :1997-2004) | the most honest table of the three |
| Audio parsing | not stated; tier 2 on macOS additionally feeds compressed audio to `AVSampleBufferAudioRenderer` (B :1984) | cross-cutting finding 1, with one more in-process parser than A |
| Default policy | `os_decoders = true`, `native_software = true` where compiled (B :2066-2068) | same exposure as A2 |
| Object count | 16 decoders, 4 hardware sessions, 4 encoders, 16 renderers, 8 layers a window, 16 audio outputs (B :2080-2087) | more kinds of object to exhaust; whether a renderer's internal decoder counts against `max_decoders` and `max_hardware_sessions` is not stated |
| Frames | budget counted until the last handle is closed and the GPU is done, clones and imported textures included (B :1441-1444) | correct and complete |
| Host memory | 32 MiB of compressed chunks per track, plus a retained GOP with `TransparentRecovery` (B :2092, :1397-1399) | bounded; larger than A |
| Frame token | a 64-bit number, "not an unguessable string", checked against the calling process (B :1499-1502) | flaw B2 |
| Host page | the guest causes `<video>` and `<canvas>` elements to be created and positioned (B :2212) | flaw B5 |
| Leaks | raw `platformCode` in error records (B :1217); budget "picked from its pool" (B :1438) | flaw B8 |

### 2.2 Strengths

- **States the limits of tier 1 with evidence** (B §2.4) and the exact list of
  what a guest loses in layer mode (B §11.2). No other design writes this down.
- **Designs the reserved family instead of naming it**: renderer verbs mapped
  to WebKit's `AudioVideoRenderer` (B §12.2), layer under the guest surface
  (B §11.2), who owns the DirectComposition tree (B :2210). This is the
  material the other two designs would need later.
- **Budget accounting is the most complete** (B §5.8, §6.3), including clones
  in flight (B risk 17).
- **Hidden-tab pump paced by ring consumption, not timers** (B :1877-1879),
  the only design that says who drives audio when timers may be throttled.
- Chunk carries `decodeTimestamp` and `Discontinuity`; the support query
  reserves a key-system chain (B :336, :321, :457).
- Policy has `background_playback` and `AllowMutedUntilGesture` (B :2071-2075).
- Raises the idea of a separate, leniently stubbed WebGPU extension module
  (B risk 16), which is the only proposal that keeps "one guest binary on
  every host" true across the wasmer-webgpu seam.

### 2.3 Flaws

| # | Sev | Flaw | Evidence | Fix |
|---|---|---|---|---|
| B1 | major | **Frame handles alias after about 68 s.** B uses gui's handle layout for frames (B :195-197) and asserts "a stale handle is `InvalidHandle`, never another object" (B :1304-1305). With 12 generation bits and a LIFO free list that is false at 60 handles a second. A double close then closes a live frame | `GUI/src/host/table.rs:55-57, 82-83, 118-119` | A §2.4 item 1 |
| B2 | major | **Guessable token behind a global hook.** Tokens are small numbers; the browser lookup is `globalThis.__wasmerMediaTakeExternalImage(token, scope)` in the worker that owns the device (B :1641). In Nauta's in-tab build that worker "is WebCore's main thread and the page realm" (nauta §1.4 [V]), and host objects there are reachable by page script unless captured early (nauta Open question 6 [V]). Page script could enumerate tokens and obtain another origin's video frames [I]. B's claim "there is nothing to guess across a trust boundary" (B :1499-1501) does not hold for that configuration | siblings §6 [V]: the existing cross-API name is 128 unguessable bits for this reason | 128-bit ids bound to a device target (C §6.1); keep the frame map in a closure, never on `globalThis` |
| B3 | major | **The token does not say which device, so the browser host cannot know where to send the frame.** `GetExternalImage(frame, &image)` names no device (B :758). The media worker posts the clone "to the GPU owner's port" (B :1848-1849), but in stock wasmer-webgpu "each guest thread has its own host and handles do not cross threads" (siblings §7 [V]). With a main thread and a compositor thread there are two owners | siblings §7 | C's `WGPUWasixExternalImageTarget`, or A's pull-on-first-copy |
| B4 | major | **Over-engineering: tier 2 is frozen in v0 on two unproven spikes and plays no extra site.** 23 functions, 7 record types, an fMP4 muxer in the JS host, a second macOS backend, transparent surfaces and layer trees in two siblings. S1 and S2 "decide whether Layer mode is real" (B :2393). Frames mode "still drops frames while [the guest] is busy" (B :2421), so it does not fix the measured cause (nauta §5.3). The power claim is "measured nowhere" (B :157). Native 1080p60 already plays with zero steady-state drops on a guest-driven pipeline (nauta §1.2 [V]) | B's own text | Ship tier 2 as a separate import module that is not frozen with `wasmer_media_v0`, after S1 and S2 |
| B5 | minor | **Layer geometry is not clamped.** `x, y` are signed window pixels (B :1059-1062) and browser layers are "absolutely positioned" in a wrapper (B :2212). Nothing says the wrapper clips, so a guest could draw video over the embedding page outside its canvas [I] | | Wrapper clips; host clamps to the window |
| B6 | minor | **DRM claim is overstated.** "DRM later is an addition, not a new tier" (B :2116). On Windows protected playback needs `IMFMediaEngine` plus an MF CDM (windows §8 [V]), which is not B's generic synchronizer; in a browser it needs encryption boxes re-emitted by the muxer or the reserved byte-stream track (B :2128-2132). Each is a new backend | windows §8; mse §4.4 | Say "the object and its slots exist; each host needs a new backend" |
| B7 | minor | **Eager rebuild after loss**, and `TransparentRecovery` replays a GOP at once (B :1394-1399): same hidden-tab loop as A5 | webcodecs §1.9 | lazy re-creation |
| B8 | minor | **Leaks to the guest**: OS error codes (`platformCode`), platform pool size through `maxHeldOutputs` | webcodecs §3.4 | drop `platformCode` from records; log it for the embedder (siblings §5 "Guests learn about their mistakes from the statuses") |
| B9 | minor | **Guest-chosen `WMEDIAAudioCategory`** is "host policy input: session category, sleep prevention" (B :824). A guest can keep the machine awake, and a communication category makes some systems lower other applications' volume [I] | | Embedder policy decides the category |
| B10 | minor | **Blocking `VideoFrameCopyTo` has no stated timeout or kill behaviour in the browser** (B :803, :1853-1856) | siblings §5: every wait sleeps in slices and checks the kill flag | slice the park; or A's staged copy |
| B11 | minor | **"Browser reach" row is moot for the first consumer.** Element playback on Safari 16.4-18.x and Firefox for Android "needs neither WebCodecs nor WebGPU nor JSPI" (B :162), but Firefox has no WebGPU on Android (webcodecs §5.4 [V]) and the Firefox Android claim is B's own unchecked [I] (B :1941). A guest that renders through WebGPU cannot run there at all | webcodecs §5.4 | Remove from the justification |
| B12 | minor | Unverified container assumptions in the element backend (Opus and VP9 in MP4 for every browser's MSE; B risk 2), five spikes in two weeks (B :2345) | B's own text | |
| B13 | minor | `sw-openh264` listed as a feature (B :2043). Cisco's binary promises Constrained Baseline only while YouTube is Main and High (linux §5.2 [V]/[I]) | linux §5.2 | drop it |

### 2.4 Score: 5

---

## 3. Design C: security and portability first

### 3.1 Where bytes are parsed, and what a malicious guest gains

| Question | Answer in C | Assessment |
|---|---|---|
| Video parsing | Table with a reported `isolation` per backend (C :1514-1523) | VideoToolbox and WebCodecs are reported `OutOfProcess`; flaw C3 |
| Audio parsing | not in the table. AudioToolbox and MF AAC are "Platform only" (C :1593) | cross-cutting finding 1; contradiction C3 |
| Default policy | `untrusted`: Wasm modules, memory-safe Rust, and platform decoders "only when they run out of process" (C :1663-1665) | right direction (linux §8 item 16); wrong facts |
| Policy model | class set, isolation set, per-codec filter, read-back and export switches (C :1652-1661) | best of the three |
| Limits | adds an instance-wide frame-handle cap, module memory and a per-unit deadline (C :1677, :1687-1688) | most complete list |
| Frame token | two 128-bit values; the image is bound to a device target and to one handle (C :1102-1105, :1150-1151) | best of the three |
| Leaks | class, isolation, acceleration, a reason code, `isolationMask` (C :393, :454-455, :893) | flaw C4 |
| Declared bounds | declared coded size is enforced before any backend; a `Key` flag is checked against the bytes; 30 consecutive failures end the configuration (C :1068-1077) | good; one over-claim (C10) |

### 3.2 Strengths

- **Policy by class and by codec, with presets**, and refusals that tell the
  embedder why (`ComponentMissing` for a Windows N edition or a missing HEVC
  pack, C :334, :1508-1510; windows Open question 9).
- **Target-bound tokens.** The device names itself, the frame is exported to
  that target, and `paths` says truthfully whether a GPU copy or a CPU upload
  will happen (C :747-753). This also answers B3 and adapter pairing
  (windows Implication 11).
- **Lazy re-creation after loss** at the next key chunk (C :1060-1061): the
  only design that cannot loop in a hidden tab.
- **Fallback only inside the class set the guest allowed**, announced every
  time (C :1062-1067).
- **Handle-and-copy rule stated as an invariant** (C :76-80), so a helper
  process later changes no import, and the backing variants are exactly the
  handles that cross a process boundary (C :1211-1213).
- "A host with media disabled still serves the module, all stubs" (C :200-203).
- DRM is named as the opposite trade (more privileged host code) and made an
  embedder decision, default off (C :1725-1727).
- The clearest JSPI table (C §8.3).

### 3.3 Flaws

| # | Sev | Flaw | Evidence | Fix |
|---|---|---|---|---|
| C1 | major | **Frame handles alias after about 68 s**, as B1 (C :204) | `GUI/src/host/table.rs:55-57, 82-83, 118-119` | A §2.4 item 1 |
| C2 | major | **`CopyTo` can write guest memory after it returned.** The media worker runs `VideoFrame.copyTo` "straight into the guest's shared memory" while the guest sleeps (C :760-762), and "the host gives up after its copy timeout and returns Error" (C :741-742). `copyTo` returns a promise and cannot be cancelled (webcodecs §3.3 [V]), so after a timeout the browser still writes into a buffer the guest now believes is its own. That is the house rule C cites, broken | siblings §2 "Who allocates" | Copy into host staging and then into the guest inside a call (A §2.4 item 2), or never time out while the promise is pending |
| C3 | major | **The default preset rests on isolation facts the research does not give.** C says `untrusted` costs "None" on macOS and in a browser because "the platform decoder is already out of process" (C :182). apple §9: "Not everything is out of process", the symbol `VTIsSecTaskEntitledForInProcessH264AndVP9Decode` exists, format descriptions are built in the caller [I], and which decoders run in the caller "was not determined" [I]. linux §6.2: Chromium's software decoders "run in the renderer's sandbox" [I], the same process as the page. AudioToolbox AAC is not classified at all, yet the M3 exit says "the `untrusted` preset passes the same test" with AAC (C :1846-1851). Either AAC is in-process and `untrusted` cannot play it, or the preset allows an in-process parser. C's own truth rule "`Unknown` is never upgraded" (C :484) is violated by reporting `OutOfProcess` before C's OQ 5 is closed | apple §9, Open question 11; linux §6.2 | Report `Unknown` until measured; define the preset by an allow-list of (OS, backend, codec) the project has measured; classify audio decoders |
| C4 | major | **The isolation vocabulary is shown to the party it protects against.** `isolation`, `isolationMask`, `acceleration` and the reason code go to the guest (C :393, :450-463, :893), and `PreferIsolated` lets the guest order by it (C :326). The embedder enforces policy; the guest gains nothing from the value except a map of which host parsers run in-process. The research asks only for a class of hardware, software, none or unknown (linux §4.3, §8 item 9) | linux §8 item 9 | Keep class in the ABI; keep isolation and reasons in the embedder API and in `ctx.usage()`; `report_unsupported_reason` default false |
| C5 | major | **Capability poisoning.** "If `Configure` fails for a non-transient reason after a `supported` answer, the host bumps the capability generation ... and answers unsupported for that signature from then on" (C :488-492). A page inside the guest that can make a configuration fail turns hardware H.264 off for every other page of that guest; if the cache is shared by a `MediaCtx`, for every other guest too [I] | | Scope the downgrade to the codec object; expire it; never let stream content change a host-wide answer |
| C6 | major | **Over-engineering: Wasm codec modules and a second ABI in v0.** The loader, `wasmer_media_codec_v0`, module workers in the browser and spike M0c serve milestone M4 (C :1853-1858). The same isolation and the same measured speed already exist as FFmpeg in the guest (linux §6.3 option F covers both). The project "publishes modules for royalty-free codecs only" (C :1643-1644), so the H.264 and AAC modules M4 needs cannot come from the project. M4's Safari 18 criterion is on a browser without `copyExternalImageToTexture` for a `VideoFrame` (webcodecs §5.4 [V]: Safari 26), where the first consumer cannot show video | linux Open questions 6, 8d | Reserve the class and the feature; build nothing until a consumer without its own decoders exists |
| C7 | major | **Default leaves Windows and Linux with no hardware decode until a helper process exists, and the freeze waits for it** (C :1703-1707, :1867-1872). Whether such a helper fits the embedding model is open (linux Open question 9). In practice every embedder sets `desktop`, as C's R3 says | linux Open question 9 | Presets yes; the helper as a later hardening step that does not gate the freeze |
| C8 | minor | **One `WMEDIACodec` handle for four codecs** departs from the converged "typed handles" for economy, not for a flaw (C :600-603) | task statement | four types |
| C9 | minor | **`WMEDIA_MAX_EVENT_SIZE = 1024`** (C :234). The constant is frozen in every guest's poll buffer; a later record above it could never be delivered to an old guest [I]. gui uses 8192 | siblings §2 | 8192, as A |
| C10 | minor | **Over-claim on bounds.** "A parameter-set sniff per key frame" (C :179) cannot enforce a size limit for codecs that may change frame size on a non-key frame (VP9 reference scaling) [I]. "Refused before any backend sees it" (C :1072-1075) holds for H.264 and HEVC parameter sets only | | parse the frame header of every chunk for VP9 and AV1 |
| C11 | minor | **Run-time policy change** (C §5.7) has no milestone and no consumer | | remove from v0 |
| C12 | minor | No time stretch (C :1301-1303), as A4. `Flush` reduces `framesWritten` (C :860), a counter that moves backwards under a concurrent position read [I] | mse §5.3 item 6 | as A4; keep `framesWritten` monotonic |

### 3.4 Score: 6

---

## 4. Site reality

"Works" means the ABI gives the guest what it needs, assuming the design's own
gating spikes pass. Guest work outside the ABI is named where it decides the
outcome.

### 4.1 YouTube watch

| Step | A | B | C |
|---|---|---|---|
| H.264 + AAC in fMP4 over MSE, macOS native | works: VideoToolbox, `AudioConverter`, output unit | works, tier 1 or tier 2 | video works under the default preset; AAC under `untrusted` is contradictory (C3); works with `desktop` |
| Same, in-tab Chrome | works if G0 passes; A1 can stall it silently when the device worker parks | works if S3 passes; B3 leaves the destination worker undefined with two device threads | works if M0a passes |
| Same, Windows | works by default (in-process MFT) | same | default answers `NoBackend`; the launcher must opt into `desktop` (C :1705-1707) |
| Same, Linux | video through VA-API where a driver exists; AAC answers `None` (no OS decoder, linux §5.5): the guest's FFmpeg decodes it and writes PCM | same | same, and no VA-API under the default |
| Format choice from capability answers | degrades on a cache miss (A3) | same; B starts a probe on a miss (B :521) but the synchronous answer is still `Pending` | same; C's key also contains class set and output target (C :445-447), so more misses |
| VP9 and Opus (WebM) | not until the guest has a WebM demuxer and `changeType` (mse §5.1 [I]); not an ABI gap | same | same |
| AV1 in fMP4, the only route above 1080p without WebM | natively, hardware on recent Apple chips only; else `None` and the site picks H.264 (apple §2.7); in-tab, whatever the hosting browser's probe says | same | same |
| Quality switch | works: ordered `Configure`, old frames stay valid | works | works |
| Seek | works: `Reset` keeps the configuration; browser cost of `reset()` + `configure()` unmeasured (A risk 4) | tier 2 hides pre-roll | as A |
| Playback beyond 60 s | stops at about 60 s for attestation, not media (nauta §1.5 [V]) | same | same |
| Pause for more than 10 s, or tab hidden | decoder reclaimed (webcodecs §1.9 [V]); recoverable; eager re-create can loop (A5) | same (B7) | recoverable; lazy re-create |
| Speed control 1.25x to 2x | pitch shifts unless the guest adds a stretcher (A4) | tier 2 with `RendererPitch` where the host has it; tier 1 as A | as A |

### 4.2 The other sites

| Site | What it needs (mse §5.2) | A | B | C |
|---|---|---|---|---|
| YouTube Shorts | the watch pipeline; several players alive; fast reuse | works; three preloaded players use 3 of 8 hardware sessions; no way to release a session without destroying the decoder | works; default cap is 4 sessions a scope (B :2083), and a renderer's hidden decoder may count too | works; cap 8 |
| TikTok | progressive MP4, H.264 + AAC; HEVC when `canPlayType` says yes; a feed of many players; muted autoplay | works; HEVC only where the OS has it (macOS yes, Windows needs a pack, windows §3.2 [V]); muted playback runs on the monotonic clock path | same | same, and `ComponentMissing` lets the embedder say why HEVC is absent |
| Twitch live | H.264 + AAC through a Wasm transmuxer in a worker; small buffers; rate nudges with pitch kept; ad discontinuities | plays; catch-up degrades (A4); discontinuity is a `Configure` | plays; tier 2 has `LowLatency` and pitch; element backend adds a re-mux | as A |
| Netflix-class | EME always (mse §4.5 [V]) | cannot work | cannot work in v0 | cannot work |

### 4.3 Are the reserved slots enough for what cannot work

Not in any design, and the missing part is not slots.

- All three reserve the right kinds of slot: an encryption chain on the chunk,
  opaque frames, key-system handle types and event ranges, a byte-stream
  feature (A §11, B §2.2, C §2.3). B additionally reserves a key-system chain
  on the support query, HDCP status and named functions.
- What no slot fixes: a native host cannot load Widevine (mse §4.4 [I]);
  FairPlay needs FairPlay-packaged content and Apple's deployment package
  (apple Open question 7); PlayReady needs `IMFMediaEngine` (windows §8 [V]);
  in a browser host the licence is bound to the hosting page's origin and the
  hosting browser's CDM (mse Open question 4), while the guest presents itself
  as another browser [I].
- What A and C leave undesigned and B designs: the layer contract among three
  projects (mse Open question 5, windows Open question 3) and the renderer's
  semantics. Their chunk struct lacks the decode timestamp the renderer needs
  (A9). The slots are sufficient only if B's sections 3.8 and 11 are kept as
  the written plan for the reserved family.

### 4.4 Hosts with missing codecs

| Host | A | B | C |
|---|---|---|---|
| Windows N (no Media Foundation, windows §3.2 [V]) | not mentioned; falls out as `None`; audio output still works; guest FFmpeg plays | mentioned (B :2053) | explicit, with `ComponentMissing` (C :1508-1510) |
| Linux server, no GPU, no audio device | every decode answer `None`; `AudioOutput` feature absent, no imitation (A :147) | headless build has a null device (B :896) | null sink by policy, flagged (C :1329) |
| Firefox for Android (no WebCodecs, no WebGPU, webcodecs §5.4, §6.1 [V]) | features absent; a WebGPU guest cannot run there at all | element backend, unchecked (B :1941) | `NoBackend` or a module |
| Safari 16.4-18.x (no `AudioDecoder`, no `VideoFrame` GPU path, webcodecs §5.4, §6.1 [V]) | audio decode `None`, guest decodes; video only by read-back | element backend and layer | audio through a module (M4) |

For the first consumer the last two rows are moot in every design: it renders
through WebGPU. Milestone criteria on those browsers (A :1703, C :1856) should
be removed.

### 4.5 Failure semantics

| Event | A | B | C | Missing in all |
|---|---|---|---|---|
| Sleep / wake | `DecoderInterrupted{SessionLost}`, `KeyRequired` at once (A :886-895) | `CodecError{Lost, KeyFrameRequired}`; tier 2 replays | `CodecLost`, lazy re-create | what the audio output reports across suspend, and whether the host clock advances during sleep, so that the `(framesPlayed, hostTime)` extrapolation does not jump [I] |
| Audio device change | handle survives; record with rate, latency, generation (A :1199-1204) | same (B :1726-1730) | same (C :1328) | nothing |
| Decoder reclaim | recoverable; eager (A5) | recoverable; eager (B7) | recoverable; lazy | an idle release the guest can ask for (below) |
| Tab hidden | guest must feed audio from a thread that needs no redraw (A :1242-1243) | tier 2 has seconds of slack; pump paced by the ring (B :1877-1879) | as A (C :1354-1356) | who queues `AudioOutputWritable` in a browser when timers may be throttled (out Open question 11); B's ring-paced pump is the answer and should be the rule for tier 1 too |
| Stalled GPU | copy fails past 8 pinned frames; decode continues (A :1045-1048) | decoder stalls loudly (B :1441-1447) | same as B | nothing |
| Guest killed mid-decode | scope close destroys everything, native path stated (A :1412-1414) | stated (B §5.11) | stated (C §5.8) | the browser path: close decoders and frames explicitly, discard clones in flight, slice every park |

---

## 5. What the final design must contain

**From A**
1. A second handle table for frames and audio data with a 20-bit generation
   (A §2.4 item 1). Verified against `GUI/src/host/table.rs`.
2. Admission-controlled event queue; an unread output record counts as open;
   "a decoder is never stalled silently" (A §4.3, §4.6).
3. A cap on frames held only by the GPU, separate from the decoder budget
   (A §6.4 item 6).
4. The host's frame budget decoupled from the platform pool by a copy
   (A §5.7).
5. `CopyTo` through host staging and a tagged request; no blocking import
   besides the wait (A §2.4 item 2).
6. Default build with no codec source; `sw-*` features opt-in; no imitated
   audio device (A §10.2, §2.3).
7. Two spikes before the spec, and the freeze gate of two consumers (A §13).

**From B**
8. Budget counts a backing until the last handle is closed, every clone in
   flight is delivered or closed, and the GPU is done (B §5.8, §6.3, risk 17).
9. `decodeTimestamp` and `Discontinuity` on the chunk; a reserved key-system
   chain on the support query (B :321, :336, :457).
10. Sections 3.8, 11.2 and 11.3 kept as the plan for the reserved renderer
    and layer, shipped later as a separate import module that is not frozen
    with `wasmer_media_v0`.
11. Audio pump and `AudioOutputWritable` paced by ring consumption, not
    timers (B §7.7).
12. The WebGPU additions in a separate, leniently stubbed module (B risk 16),
    so that a guest binary still instantiates on an older wasmer-webgpu.
13. The isolation column of B §9.3, extended with audio decoders, in the
    documentation.
14. Policies `background_playback` and muted-until-gesture (B :2071-2075).

**From C**
15. `MediaPolicy` by class set and per-codec filter, with named presets and
    `report_unsupported_reason` (C §10.4). Isolation stays on the embedder
    side (C4).
16. Device-target-bound 128-bit image ids and truthful `paths` (C §6.1).
17. Lazy session re-creation at the next key chunk after any loss (C §5.6).
18. Fallback only inside the class set the guest allowed, announced each time
    (C §5.6).
19. Declared coded size as an enforced bound; the `Key` flag checked against
    the bytes; a consecutive-failure cut-off (C §5.6).
20. The must-understand bit on `ChunkEncryption`; `protected_content` as an
    embedder decision, default off (C §2.3, §11).
21. The media module always served, all stubs when disabled (C §3.1).
22. The handle-and-copy invariant and process-crossing backing variants, so a
    helper process is possible later without an ABI change (C §2.1, §6.3).

**In none of the three; must be added**
23. The match rule for the synchronous capability cache (A3).
24. A place for audio decoders in the policy and in the parsing table
    (finding 1).
25. A budget for decoder-internal memory (charge coded area times DPB depth
    at `Configure`) and a cap on decoded pixels per second per scope
    (finding 3).
26. Hardware sessions arbitrated across all scopes of a context, a guest call
    that releases the platform session and keeps the decoder, and a record
    when a session becomes available again (mse §5.3 item 7; feeds).
27. Audio output state and clock behaviour across system sleep.
28. The browser kill path, and a rule that no host JS object holding frames is
    reachable from `globalThis` in a worker that also runs page script
    (nauta §1.4, Open question 6).
29. Embedder-set stream name and audio category (A7, B9).

---

## 6. Contradictions with the research

| Claim | Design | What the research says |
|---|---|---|
| The `untrusted` preset costs nothing on macOS and in a browser because the platform decoder is out of process | C :182, :1663-1665 | apple §9: which decoders run in the caller "was not determined" [I]; a private in-process entitlement symbol exists [V]. linux §6.2: Chromium software decoders run in the renderer [I] |
| VideoToolbox and WebCodecs report `isolation = OutOfProcess` | C :1516, :1519 | same sources; also against C's own rule that `Unknown` is never upgraded |
| The `untrusted` preset passes a 1080p60 H.264 + AAC test on macOS | C :1846-1851 | AAC goes through AudioToolbox; no report says it is out of process; linux §6.2 [V] shows browsers isolate it themselves |
| "A stale handle is `InvalidHandle`, never another object" for frames | B :1304-1305; adopted by C :204 | `GUI/src/host/table.rs:55-57, 118-119`: 12-bit generation, wraps |
| The token needs no secrecy: "nothing to guess across a trust boundary" | B :1499-1501 | nauta §1.4 [V]: the in-tab engine worker is the page realm; siblings §6 [V]: the existing cross-API name is 128 unguessable bits |
| Slice data is parsed "in Apple's sandboxed decoder service for most decoders" | A :1425 | apple §9: not determined |
| "The licence burden is the OS vendor's" stated as fact | A :1480, B :2041, C :1586 | linux §5.5 tags it [I]; linux Open question 8a is open |
| Tier 2 extends reach to Safari 16.4-18.x and Firefox for Android | B :162, :1940-1941 | unverified; B's own [I]; webcodecs §5.4 [V]: no Firefox WebGPU on Android |
| "DRM later is an addition, not a new tier" | B :2116 | windows §8 [V]: protected playback is `IMFMediaEngine` plus an MF CDM, a different pipeline; mse §4.4 limits |
| Firefox desktop plays through a fallback inside the copy import | A :1703 | siblings §3b, §4, §8 item 13 [V]: wasmer-webgpu's JS SDK refuses to run without JSPI and its browser host is tested in Chrome only |
| `sw-openh264` as a useful opt-in | A :1483, B :2043 | linux §5.2: Constrained Baseline only per its README [V]; YouTube is Main and High [I] |

Unproven in all three, correctly flagged by each: the cross-worker frame hop
(webcodecs Open question 2), the wgpu IOSurface chain (apple Open question 4),
browser audio clock quality (out Open question 10).

---

## 7. Decisions for the owner

1. **Default policy.** (a) OS decoders allowed in the embedder's process on
   every OS (A, B). (b) Only decoders verified to run outside the process, so
   Windows and Linux have no hardware decode until a helper exists or the
   embedder opts in (C). (c) Cargo default builds headless only, the CLI flag
   enables OS backends, and presets choose (a) or (b).
2. **Frame token.** (a) 128-bit bearer id per handle (A). (b) 64-bit number
   checked against the calling process (B). (c) 128-bit id bound to a
   device target, two more WebGPU imports (C).
3. **Tier 2.** (a) Frozen in v0 (B). (b) Names reserved only (A, C).
   (c) Designed now, shipped later as a separate unfrozen module.
4. **Encoders.** The brief says decode and encode. (a) In the v0 header, real
   backends later (B, C). (b) Reserved by name (A). No site in the walk needs
   them.
5. **Wasm codec modules.** (a) Built in v0 with a second ABI (C). (b) Reserved
   (A, B), since FFmpeg in the guest gives the same isolation today and the
   project cannot publish H.264 or AAC modules.
6. **FFmpeg with H.264 and AAC in the guest.** It is the fallback in all three
   designs and it is the only codec code the project itself distributes. AAC
   has no free tier and an initial fee (linux §5.1 [V]). Keep it, drop AAC
   where the host decodes it, or replace Linux audio with Opus (needs a WebM
   demuxer in the guest)? Needs counsel (linux Open question 8).
7. **DRM.** Is a Netflix-class site ever a goal? If yes, on which host: a
   browser host through the hosting browser's CDM, FairPlay on Apple,
   PlayReady on Windows? If no, the renderer tier is justified by power and
   smoothness alone.
8. **Disabled media.** Should a host without media still serve
   `wasmer_media_v0` as stubs (C), which changes the SDK and CLI defaults, and
   should the WebGPU additions live in a lenient module (B risk 16)?
9. **What the guest may learn about the host.** Class only (hardware,
   software, none, unknown), or also isolation, reason codes and OS error
   codes?
10. **Playback rate.** Host time stretch as a feature before the browser
    milestone, or a guest library?
11. **Browser targets.** Are Firefox and Safari before 26 targets at all, given
    that the first consumer needs WebGPU and JSPI?

---

## 8. Gating experiments, in order

Cheapest and most design-shaping first. Each names what it decides.

1. **Capability trace** (days). Log every `isTypeSupported`, `canPlayType` and
   `decodingInfo` call YouTube, Shorts and TikTok make from the in-tab guest,
   and the formats chosen under three answer tables. Decides the cache key and
   miss rule (A3) and the support-query struct. Closes mse Open questions 1, 2.
2. **Browser frame hop** (A G0, B S3, C M0a), extended: park the device worker
   for 5 s and count pinned clones; kill the guest with clones in flight; run
   with two device-owning threads. Decides where decoders live, the budget
   rule (A1) and the token's target (B3).
3. **Browser audio clock** (A G1), extended: tab hidden for 10 minutes, a
   Bluetooth switch, a sleep and wake. Decides who produces
   `AudioOutputWritable`, the `Estimated` rule and the suspend semantics.
4. **Reclaim and resume.** Chrome and Safari: pause 15 s in the foreground;
   hide the tab while playing. Measure whether the decoder is reclaimed, the
   time to the first frame after resume with lazy re-creation and decode-only
   pre-roll, and that no create-and-lose loop occurs.
5. **macOS isolation probe** (C OQ 5, apple Open question 11), extended to
   `AudioConverter`: decode each codec while sampling the process and the
   decoder service. Decides whether an "out of process only" preset means
   anything on macOS.
6. **Hardware session limits.** Per platform, open sessions until creation
   fails; observe what another application's video does meanwhile; run three
   Shorts players and a ten-player feed. Decides the default caps and the idle
   release rule.
7. **Native sleep and wake.** VideoToolbox invalidation, the output unit and
   the host clock across suspend. Decides the audio state machine.
8. **wgpu IOSurface chain** (A M4, B S4, C M0b), with a recycled-surface check
   by frame hash.
9. **Windows probes.** An N edition, a machine without the HEVC pack, and the
   D3D11 to D3D12 hand-off (windows Open question 5).
10. **Legal review** of linux Open question 8 before any software codec or
    module leaves the repository.
11. Only if decision 3 is (a) or (c): B's S1 and S2. Only if decision 5 is
    (a): C's M0c.
