# Judge: performance and implementability on every host

Date: 2026-11-11. Lens: performance and implementability only. Other lenses
(security, API shape, scope) are judged elsewhere. Nothing was built or run.

**Citations.** `A §n`, `B §n`, `C §n` are sections of `design-a.md`,
`design-b.md`, `design-c.md` in this directory. Research reports are cited by
file name and section (`output-sync §2.1`). `PLAN:n` is
`docs/plans/youtube-playback.md` line n. `GUI/`, `WGPU/` are the sibling
checkouts under the session scratchpad `refs/`. **[V]**/**[I]** repeat the tag
the research gave the claim. **[J]** marks my own inference.

---

## 0. Verdict

| | Design A | Design B | Design C |
|---|---|---|---|
| Score (this lens) | **7** | **6** | **5** |
| Reaches "YouTube 1080p60 with sound" on Chrome in-tab and macOS soonest | **yes** | last | close second |
| Best ceiling (smoothness under a busy guest, power, audio robustness) | no | **yes** | no |
| Risky assumptions gated before the spec | best gates (numeric, with kill rules) | most gates, least realistic schedule | good frame gates, no audio gate |

- **Winner as the base: A.** Smallest thing that can reach the bar, and the
  only design whose first two gates carry numeric kill criteria including a
  power ratio (A §13 G0, G1).
- **Best ceiling: B.** It is the only design in which audio and video survive
  the main-thread stalls this repository measured (0.44-0.99 s, PLAN:269)
  without new guest threads. Its cost is that five unproven things must all be
  built before the spec is fixed.
- **No design, as written, meets the bar during a 500 ms guest stall with
  tier 1 alone.** Section 3 shows the arithmetic. Three small grafts fix most
  of it without adopting all of B (section 5.1).

---

## 1. Load-bearing claims: what the research verified

Every design rests on the same handful of claims. Status per the research:

| # | Claim | Research status | Who relies on it | Gated by |
|---|---|---|---|---|
| 1 | WebCodecs outputs are tasks on the owning global's loop, so a blocked guest worker sees none | [V] spec, consequence [I] but direct (webcodecs §1.3) | A, B, C (media worker) | n/a |
| 2 | A `VideoFrame` crosses workers without a pixel copy (transfer or serialise) | [V] spec (webcodecs §3.5) | A, B, C | n/a |
| 3 | A frame that crossed workers is still GPU-side for `copyExternalImageToTexture` | **[I]** (webcodecs §5.3 last bullet, Open question 2) | A, B, C | A G0, B S3, C M0a |
| 4 | `copyExternalImageToTexture(VideoFrame)` is "1 GPU blit, 0 CPU" | **[I]** (output-sync §2.1 table; webcodecs §5.2) | A §12.3, B §12.4, C §12.3 state it as the result | same |
| 5 | Per-frame hand-off cost at 60 fps is negligible | **not measured** (output-sync Open question 6; prior-art Open question 1) | A, B, C | same |
| 6 | A host worker that runs no guest can share the SDK module's memory, write records and wake a guest parked in `wguiInstanceWaitEvents` | **[I]** in every design (siblings §7 says mechanism 1 is "only available to hosts written in Rust inside the SDK module") | A, B, C | A G0 "first day", B S5; **C: no explicit gate** |
| 7 | JSPI exists in Safari in late 2026 | **unknown** (siblings Open question 2) | every WebGPU frame path | A open question 1, C R2; no experiment scheduled in any |
| 8 | Browser audio position from worklet counters plus a page-published `getOutputTimestamp` is good enough as master clock | **[I]** throughout (output-sync §5.3; prior-art Open question 5) | A, B, C | A G1; B risk 10 (no milestone); **C: R8, measured only at M2** |
| 9 | wgpu 29 IOSurface chain (`texture_from_raw` -> `create_texture_from_hal`) validates and samples correctly | each step [V], chain **[I]**, "was not run" (apple §6.2, Open question 4) | A stage 2, **B v0 Frames on macOS**, **C v0 on macOS** | A M4, B S4, C M0b |
| 10 | D3D11 decode output read on wgpu's D3D12 queue without fence support | **unverified** (windows Open question 5) | B, C Windows v0; A falls back to CPU planes | A risk 12, B risk 12, C OQ 6 |
| 11 | A system or browser video layer saves power over a guest GPU pass | **[I]** (mse-eme §3.2 "Power" row; apple §6.4; windows §6.4) | B §2.4 power row | B S2 natively; **no browser power criterion in S1** |
| 12 | `VideoFrame.copyTo` writes into a view on shared Wasm memory | [V] IDL only (webcodecs §3.3); issue #955 open; no browser test | A (staging), B §8.2, C §3.7 | none |
| 13 | Worker timers and `Atomics.wait*` are not throttled in hidden tabs | **not established** (output-sync Open question 11) | every tier-1 audio pump | A open question 2, B risk 11, C OQ 13 |

Reading: the browser frame path (3, 4, 5), the worker topology (6) and the
audio clock (8) are unproven for all three. A and B gate all three before the
spec; C gates the frame path only.

---

## 2. End-to-end traces

One 1080p60 H.264 access unit (about 17 kB at 8 Mb/s) and one AAC packet
(1024 frames, about 47 packets/s). "Hop" = a hand-over to another thread or
process. "Calls" = guest imports per frame or packet, steady state.

### 2.1 Video frame

| Host | Design | Compressed copies (host side) | Decoded copies | Hops on the frame path | Guest calls / frame | Where it can stall |
|---|---|---|---|---|---|---|
| **In-tab Chrome** | A | 2: guest -> SAB ring, ring -> `EncodedVideoChunk` (A §8.3) | 0 CPU [I], 1 GPU blit [I] | guest -> media worker (`Atomics.notify` -> `waitAsync` task) -> browser decoder -> media worker output task -> `postMessage(clone)` to device worker -> copy. Close goes back by ring | 4 + 1 `GetPosition` per redraw (A §12.3) | (a) clone delivery needs one turn of the **device worker's** loop: with the stock guest-owned device that only happens while the guest is JSPI-suspended (siblings §3b); (b) the guest main thread picks and copies, so a long task freezes video; (c) WebCodecs pool exhaustion is silent (webcodecs §3.4) and the pool size is unknown; (d) first frame per device always suspends (prefetch starts "after the first claim", A §8.3) |
| | B tier 1 | 2 (B §8.2) | same | same; the clone is posted when the guest calls `GetExternalImage` | 5 | same as A; a guest that asks for the token at draw time suspends on every frame |
| | B tier 2 Frames, generic | 2 | same | same, but `AcquireFrame` returns the handle **at the redraw**, then token, then post, then copy (B §7.6, §8.2) | about 5 (B §12.4) | **the copy import waits for a cross-worker message on every frame by construction**; S3 does not test this order |
| | B tier 2 Layer, element | 3: ring, `moof+mdat` build, `appendBuffer` | 0 (browser composites) | guest -> media worker -> MSE. Element control and geometry on the page thread | 1 (enqueue) | re-mux start-up and gap behaviour unproven (B risk 1); geometry trails the canvas with `OffscreenCanvas` (B §11.3, risk 3); Safari gesture rules for `play()` not researched [J] |
| | C | 2 (C §8.2) | same as A | same as A; clone posted at the explicit `Export` (C §8.4) | 5 (C §2.6) | as A, minus (d): `Export` names the target device, so the first frame can be early too |
| **In-tab Safari 26** | all | as Chrome | as Chrome, **unproven**: claim 3 was "expected yes in Chrome" only (webcodecs §5.3) | as Chrome | as Chrome | everything above, plus: JSPI status unknown (claim 7): without it wasmer-webgpu refuses to run (siblings §3b) and **no design shows a pixel through WebGPU**; B's Layer mode still needs the guest's WebGPU canvas for the page itself |
| **macOS native** | A stage 1 | 2: guest -> host, host -> `CMBlockBuffer` | 1 CPU (IOSurface -> staging) + upload + 1 RGBA blit (A §6.6) | guest thread -> decoder thread -> VideoToolbox callback thread -> reorder queue -> event queue -> guest; wgpu submit | 4 | budget stall is loud; blit and RGBA texture (8.3 MB against 3.1 MB NV12) are new GPU work compared with today (nauta-consumer §1.2 step 5: Graphite samples YUV directly) |
| | A stage 2 (M4) | 2 | 0 CPU + 1 blit, on claim 9 | same | 4 | claim 9 |
| | B | 2 | **0, no extra pass**: plane textures go to Graphite as today (B §6.5, §12.2), on claim 9 | same | about 9-10 [J]: decode, poll, token, import, 2 views, bind group, 2 releases, close | claim 9; per-frame texture creation and release in wgpu-core is unmeasured [J] |
| | C | 2 | 0 CPU + 1 blit, on claim 9 **in v0** (C §6.5) | same | 5 | claim 9; if M0b fails C's v0 has no stated wgpu path except "Dawn first" (C §13) |
| **Windows native** | A | 2 (+ Annex B conversion) | v0 "may ship with `CpuPlanes` first": 1 CPU read-back + upload + blit (A §6.6) | guest -> per-decoder MTA thread -> MF work queue -> event queue | 4 | fixed MFT texture array: host copies out of the pool (A §5.7) |
| | B | 2 | 0 CPU, 1 GPU copy (+ planes import), on claim 10 | same | as macOS | claim 10; no CPU fallback stated for the planes path |
| | C | 2 | 0 CPU, 2 GPU, on claim 10 | same | 5 | claim 10; **default policy `untrusted` refuses MFT until M6** (C §10.4) |
| **Linux VA-API** | A, B, C | 2 + host parse (`cros-codecs`) | 1 CPU (surface -> CPU planes) + upload (+ blit in A and C): wgpu 29 cannot import a dmabuf [V] (linux §1.6) | guest -> codec thread -> driver | 4-5 | read-back from GPU-mapped memory at 2160p60 is unmeasured [J]; NVIDIA has no path (all three: "NVDEC not at all"), so the guest's FFmpeg at 46-49 % of a core (PLAN:178,182) is the answer there |

Observations:

1. In the browser all three are the same pipeline. They differ only in **when
   the clone is posted**: A by a prefetch heuristic, B on token request, C on
   an explicit `Export`. C's is the only one that is correct for the first
   frame, for two devices (main and compositor) and after a device
   replacement. B's tier-2 Frames order is the worst of the three.
2. Natively on macOS only **B** keeps what Nauta already has (Graphite
   sampling the planes) and removes the copies. A and C insert an RGBA blit.
   A is honest about it (A §6.6 last paragraph); C lists it as R7.
3. A §6.6 says of stage 1 "the blit replaces a plane upload it does today".
   Its own table row says "1 upload + 1 blit". Stage 1 removes one CPU copy
   and adds one GPU pass; it does not remove the upload. A's M2 target (22 %
   of a core, today 21-22 %, PLAN:181) agrees with the table, not the
   sentence.
4. Host calls are 4-10 per frame, 240-600 per second. Against 50k-150k DOM
   binding calls per second during YouTube work (PLAN:235) this is noise in
   every design.

### 2.2 Audio buffer

| Host | Design | PCM copies | Guest calls / packet | Guest thread needed to keep sound alive | Clock source |
|---|---|---|---|---|---|
| **In-tab** | A | 4: `AudioData.copyTo` -> PCM pool, pool -> guest memory (`CopyTo`), guest -> ring (`Write`), ring -> worklet (A §8.3) | 4: decode, copy, write, close (about 190/s) | **yes, twice per packet** | worklet `(framesConsumed, currentFrame)` + page `getOutputTimestamp` "a few times a second" [I] |
| | B tier 1, C | 3: `WriteData` moves pool -> ring inside the host (B §3.7, C §3.9) | 3 | yes, once per packet | same |
| | B tier 2 | 3, none through the guest | 1 (enqueue) | **no**: the media worker pumps, paced by ring consumption (B §8.4) | same, or the element's `currentTime` |
| **macOS** | A | 3: converter -> block, block -> guest, guest -> ring | 4 | yes | own DefaultOutput unit, `mHostTime` + device latency (A §9.2; apple §7 [V]) |
| | B | 2 (`WriteData`); tier 2: compressed audio into `AVSampleBufferAudioRenderer`, no PCM in our code | 3; 1 | tier 1 yes; tier 2 no | tier 1 as A; tier 2 the synchronizer's timebase (apple §5.1 [V]) |
| | C | 2 (`WriteData`) | 3 | yes | **cpal** (C §9.2), which changes the device's physical sample rate [V] (apple §7): contradicts C §7.2 |
| **Windows** | all | as macOS tier 1 | 3-4 | yes | `IAudioClock::GetPosition(position, qpc)` [V] (windows §7) |
| **Linux** | all | no OS AAC decoder: the guest decodes AAC and uses `Write` (2 copies) | 2 | yes | cpal `playback` instant: predicted, latency may be unknown (output-sync §5.1 [V]; linux Open question 10) |

Observations:

1. PCM volume is trivial (about 0.4 MB/s). The cost that matters is not the
   copies: it is that **tier-1 sound depends on a guest thread running every
   21 ms**, behind a ring of 500 ms (A §7.1, B §7.2; C gives no default).
2. A alone forces decoded PCM through guest memory for the common
   decoder-to-speaker path. `WriteData` (B, C) removes two copies and one
   call per packet for free.
3. The clock is equally [I] in all three browser hosts. A has a spike for it
   (G1); C does not.

---

## 3. The 500 ms test: guest main thread busy

Measured here: worst main-thread stall in YouTube's first 12 s is
0.44-0.99 s after the fixes; 197-248 frames dropped against Chrome's 8;
cause "Frames are presented by the main thread" (PLAN:269-283). The codec
seam is "Main thread only" (`src/embedder/BibMediaCodec.h:10`).

What each design holds on the host while the guest is away, at 60 fps:

| | Compressed video ahead | Decoded video ahead | Audio ahead | Guest-requestable? |
|---|---|---|---|---|
| A | 16 chunks = 267 ms (A §4.6) | `maxOpen` 8 = 133 ms (A §5.7) | ring 500 ms; nothing decoded beyond it reaches the ring without the guest | frames yes (to 16); **input depth no** (no field in `WMEDIAVideoDecoderConfig`, A §3.3) |
| B tier 1 | 16 chunks (B §3.4 `maxQueuedChunks`) | `maxHeldOutputs` | ring about 500 ms | yes, both |
| B tier 2 | `highWaterDuration`, "seconds" (B §2.4, §3.8) | host ready queue | host pumps: unlimited by the guest | yes |
| C | `maxPendingChunks`, host-stated, default not given (C §4.4) | `minOpenFrames`, up to 16 | `ringFrames`, default not given, max 2 s | frames yes; **input depth no** |

Outcome of one 0.5 s and one 0.99 s stall [J, arithmetic from the table]:

| Design, configuration | Video | Audio | After the stall |
|---|---|---|---|
| A or C as specified, main thread presents and pumps (Nauta today) | frozen for the whole stall: 30 / 59 frames | 0.5 s: just survives a full 500 ms ring; **0.99 s: about 490 ms of silence** | every held frame (8) and every queued chunk (16) is late; the guest must close or decode-and-drop about 24 pictures before a current one appears: freeze is stall + catch-up |
| A or C + guest compositor-thread picker (A M5; C §11) | smooth for 400 ms (8 decoded + 16 queued pictures, the picker closes frames so decoding continues), then **freezes** until the main thread feeds again: 6 / 35 frames lost | as above unless audio also moves to its own guest thread | none for stalls under 400 ms |
| B tier 2 Frames, main thread acquires | frozen for the stall | **no gap** | none: the host kept decoding and dropping, `AcquireFrame` returns the current frame at once |
| B tier 2 Frames + compositor-thread acquire | **smooth** | no gap | none |
| B tier 2 Layer | **smooth** | no gap | none |

Findings:

1. **A's gate is softer than the measurement.** G1 stalls the feeder 250 ms
   every 2 s against a 500 ms ring. The measured worst case is 0.99 s. G1
   passes while YouTube's boot would still gap. Fix: test 1 s every 5 s.
2. **A and C cannot buffer more than about 0.4 s of 60 fps video on the host**
   even with a perfect guest compositor thread, because the input queue is
   counted in chunks (16) and is not requestable. Fix: bound input by
   duration or bytes and let the guest ask (B's `highWaterDuration` idea
   applied to tier 1). The byte limit is already 16 MiB in all three.
3. **Tier-1 sound needs the guest.** A host-side link from an audio decoder
   to an audio output (the host moves decoded blocks into the ring in order
   as space allows; the position snapshot reports the media timestamp being
   heard) would make sound independent of every guest thread at the cost of
   one function. None of the designs has it; B's tier 2 gets the effect only
   with the whole renderer [J].
4. **In a browser the "compositor thread" fix is not free.** A second guest
   thread is another Worker and "GPU objects belong to the worker that
   created them" (siblings §7). Smooth video under a busy main worker
   therefore needs Nauta's experimental shared GPU owner
   (`tools/wasix/browser-page/shared-gpu-owner.js`, which today accepts only
   an `ImageBitmap`, line 142) or a host-presented layer. A says this plainly
   (A §14.1); C asserts that "v0 already serves" the fix (C §11) and has no
   milestone criterion for it at all.
5. A/V sync **accuracy** is the same in all three while playing: the clock is
   the device's. The difference is continuity, above.

---

## 4. Per design

### 4.1 Design A (codec-first minimal): score 7

Strengths:

- Two one-week spikes before any spec, each with numbers and a stated change
  of course: frame hop (0.5 % drops, 2 ms p95, total browser CPU within 1.3x
  of `<video>`, repeated at 2160p30) and audio clock (A §13 G0, G1). The CPU
  ratio is the only power criterion on a browser gate in the three designs.
- Staged macOS path that cannot fail: stage 1 uses only code that exists
  (`WGPU/src/host/upload.rs`, present in the checkout), stage 2 is gated
  with a fallback to Dawn (A §13 M4).
- Windows honesty: "may ship with `CpuPlanes` first" instead of resting on
  claim 10 (A §6.6).
- Own DefaultOutput unit on macOS instead of cpal, as apple Implication 16
  asks (A §9.2).
- States what it does not deliver: power parity and independence from the
  guest's threads (A §14.1).
- 20-bit generations for frame handles (A §2.4 item 1): a 12-bit generation
  wraps in 68 s at 60 fps. B and C keep 12 bits for frames (B §3.1, §4.6;
  C §3.1).

Flaws:

| Sev. | Flaw | Evidence | Fix |
|---|---|---|---|
| major | Sound and video starve in the measured stall; G1 does not test it | section 3 findings 1-3; PLAN:269 | G1 at 1 s per 5 s; requestable input depth by duration; `WriteData` plus a decoder-to-output link |
| major | Decoded audio makes a round trip through guest memory on the common path | A §8.3 "Audio data", §12.2 `mediaSourceCodecAudio` row; B §3.7 and C §3.9 avoid it | add `wmediaAudioOutputWriteData` |
| major | macOS v0 has no measurable gain over today's ad-hoc stack: M2's target is today's number, and Graphite loses its YUV path until a reserved import | A §13 M2 (22 %, today 21-22 %); A §6.6; nauta-consumer §1.2 step 5 | make plane import (B §6.2 A') the first native zero-copy form, with the blit as the universal fallback |
| major | Prefetch is a heuristic keyed on "the first claim from a given device worker": first frame always suspends; undefined with two devices or after a device replacement; posts a clone for every output whether or not it is shown | A §8.3 "Frame to texture" [I] | C's explicit `Export(frame, target)` |
| minor | "Both research threads ... reached the same conclusion" on the media worker | prior-art Open question 1 and webcodecs Open question 1 both say "needs a measurement / a spike"; nauta-consumer Implication 11 lists two options | present it as the hypothesis G0 tests, and test the co-located topology in G0 too |
| minor | G0 and G1 name Chrome only; M3's Safari criterion is "plays with sound" | A §13 | run both spikes on Safari 26 |
| minor | "the blit replaces a plane upload" contradicts the design's own table | A §6.6 | correct the sentence |
| minor | GPU pairing by embedder hint only | A §9.2 [I] | C's target id carries the adapter |

### 4.2 Design B (two tiers from day one): score 6

Strengths:

- The only design that answers the measured failure with a mechanism instead
  of guest homework: the host holds seconds of samples, pumps audio itself
  and, in Layer mode, presents without the guest (B §2.4, §5.10).
- Plane import on macOS in v0: zero copies and no extra GPU pass, matching
  what Graphite already consumes (B §6.5, §12.2).
- `WriteData`, requestable `maxQueuedChunks`, `reorderFrames` and
  `pendingOutputs` in tier 1 (B §3.4, §3.7, §5.1).
- Offers decoders co-located with a GPU owner whose loop is free
  (`mediaWorker: "gpu-owner"`, B §8.1) and gates the choice (S3).
- Names Safari 26 in its browser spikes (B §13 S1, risk 6).
- Tier 1 lands before tier 2 on each host (B §13), so a tier-2 slip does not
  block codecs.

Flaws:

| Sev. | Flaw | Evidence | Fix |
|---|---|---|---|
| blocker (for "soonest") | Scope before the first real frame: 92 functions in the headless host including the generic synchronizer, layers and encoders (M1); five spikes in "two weeks", one of which (S1) contains an fMP4 muxer, an MSE pipeline window and a transparent WebGPU canvas | B §2.1, §13 M0, M1 | freeze tier 1 first; keep tier 2 in a separate feature-gated spec section that M1 does not have to pass |
| major | Tier-2 Frames in the browser is late by construction: the frame is chosen at the redraw, the token is asked then, the clone is posted then, and the copy awaits it | B §7.6, §8.2, §8.4 "[I]"; S3 measures the tier-1 order only | the host knows the timeline: post the next predicted frames to the device worker ahead (a prefetch that is exact here) |
| major | The power claim for Layer mode is unmeasured everywhere and has no browser criterion | B §2.4 "measured nowhere"; mse-eme §3.2 Power row is [I]; S1's pass list has no CPU or power line; a non-opaque full-window canvas over a `<video>` may defeat overlay promotion [J] | add "total browser CPU and GPU-process CPU against `<video>` alone" to S1 and S2 |
| major | Two tier-2 implementations on macOS (AVFoundation and generic) plus two in the browser (element and generic) must agree on stall, seek and time-action behaviour | B §9.2, §8.4, risk 5 | ship the generic synchronizer only; add OS objects when a feature needs them (PiP, FairPlay) |
| major | Layer mode needs composition changes in wasmer-gui on four hosts and a new surface target in wasmer-webgpu on Windows; each is its own unproven spike | B §11.3; apple Open question 6; windows Open question 3 | start with one host (browser generic presenter: a worker-drawn canvas under the guest canvas, B §8.4) and gate the rest |
| major | Element backend autoplay on Safari: `play()` is issued after the click has made a round trip through the guest, outside the gesture handler; "retries on the next input event" means a second click | B §8.4 "Autoplay"; not covered by any research report [J] | page half unlocks elements inside every gesture; add to S1 |
| minor | Plane import costs two texture creations and releases per frame through wgpu-core; unmeasured | B §6.2, §6.3 [J] | measure in S4; pool imported textures per IOSurface id |
| minor | 12-bit handle generations for frames | B §3.1, §4.6 | A's 20-bit frame table |
| minor | `VideoFrame.copyTo` straight into guest memory rests on IDL only | webcodecs §3.3, issue #955 | probe in S3 |
| minor | Tier-1 audio keeps the 500 ms ring and the guest pump, so a guest that stays on tier 1 has A's starvation | B §7.2, §7.7 | section 3 finding 3 |

### 4.3 Design C (security and portability first): score 5

Strengths:

- Best frame hand-off contract: an explicit `Export(frame, target)` early,
  a per-device target id that also carries adapter identity for decoder
  placement, and a `paths` answer (C §6.1, §8.4).
- Pinpoints where the JSPI dependency sits and offers the way out (a GPU
  owner worker) (C §6.5 last paragraph, §8.3).
- M0a's third criterion detects a hidden copy: blit time for a transferred
  frame within 10 % of a same-worker frame, at 1080p60 and 2160p60 (C §13).
- `WriteData`; `reorderDepth` in `CodecConfigured`; `Discontinuity` and
  `Concealed` frame flags.
- The same core runs as native, wasm-in-SDK and (later) behind a helper;
  byte-identical transcripts are an M1 exit (C §13, R12).

Flaws:

| Sev. | Flaw | Evidence | Fix |
|---|---|---|---|
| major | No acceptance criterion for the measured failure: M2 and M3 exits speak of "steady state" only; the first-12-s drops (197-248) appear in no milestone | C §13; PLAN:272 | adopt A's M5 and B's M3 stall criteria |
| major | No audio-clock spike; the browser clock is "measured at M2", after the spec and the headless host | C §14.1 R8; claim 8 is [I] | add A's G1 to M0 |
| major | Default policy denies hardware decode on Windows and Linux until M6; on those hosts the default answer is a Wasm module at about 2.2x CPU with a 1080p60 H.264 ceiling, or nothing | C §2.6, §10.4, R3 | owner decision; under this lens the default should be `desktop` for a windowed runner |
| major | Order: Wasm codec modules and the policy matrix (M4) come before Windows and Linux (M5) | C §13 | swap |
| major | macOS v0 rests on the unproven wgpu chain **and** adds an RGBA blit, so it is both riskier than A's stage 1 and slower than B's planes | C §6.5, R7; claim 9 | A's stage 1 as the floor, B's plane import as the target |
| major | cpal on macOS | C §9.2 against apple §7 [V] "It changes the device's physical format / sample rate" and C's own §7.2 | own DefaultOutput unit (A, B) |
| minor | Input depth and ring default are host-stated and not requestable | C §3.5, §4.4, §3.9 | section 3 finding 2 |
| minor | "At the budget the host ... stops feeding its backend" under-specifies in-flight units: chunks already given to WebCodecs still produce frames the host must hold | C §5.4; webcodecs §3.4 | state "feeds at most budget minus open minus in flight" |
| minor | Claim 6 is not tagged [I] and has no gate before M1 | C §8.2 "calls an exported function of the SDK module" | A's G0 "first day" check |
| minor | Firefox row is all [I] by its own admission | C §6.5 | fine as stated; keep out of exit criteria |
| minor | One Worker per codec-module instance adds a hop per software frame; unmeasured | C §8.1 [I] | measure in M0c |

---

## 5. Cross-cutting

### 5.1 What the final design must contain

| # | Graft | From | Why (this lens) |
|---|---|---|---|
| 1 | Two pre-spec spikes with numeric kill rules, including "total browser CPU within 1.3x of `<video>`" | A §13 G0, G1 | the only power and clock evidence before the ABI |
| 2 | Hidden-copy check: blit time for a cross-worker frame within 10 % of same-worker, 1080p60 and 2160p60, Chrome and Safari 26 | C §13 M0a; B S3 | closes claims 3-5 |
| 3 | Explicit `Export(frame, target)` with a per-device target id | C §6.1, §8.4 | correct for first frame, two devices, device replacement; carries adapter pairing |
| 4 | Decoder placement option "in the GPU owner worker" and a measurement of both | B §8.1, S3 | zero frame hops where the owner's loop is free (Nauta's shared owner) |
| 5 | `wmediaAudioOutputWriteData` | B §3.7, C §3.9 | removes two copies and one call per packet |
| 6 | Requestable input depth (count or duration) and frame budget; `reorderFrames`/`pendingOutputs` reported | B §3.4, §5.1 | section 3 finding 2 |
| 7 | **New**: host-side link from an audio decoder to an audio output, with the heard media timestamp in the position snapshot | none [J] | sound independent of guest threads without tier 2 |
| 8 | Plane import as the first native zero-copy form; RGBA copy as the universal form | B §6.2 | keeps Graphite's YUV path; A's and C's blit is extra work natively |
| 9 | Stage 1 CPU-planes path on every native host as the floor | A §6.6 | nothing in v0 depends on claims 9 or 10 |
| 10 | Own output unit on macOS; no device-rate change | A §9.2, B §9.2 | apple §7 |
| 11 | 20-bit generations for frame and audio-data handles | A §2.4 | 60 handles per second |
| 12 | Stall acceptance tests: guest stalled 1 s every 5 s, 0 underruns in 5 min; frames dropped in YouTube's first 12 s | B §13 M3; A §13 M5 | the measured failure becomes an exit criterion |
| 13 | A host-presented layer as the first tier-2 step, generic presenter only (browser: worker-drawn canvas under the guest canvas; macOS: one `CALayer`), behind a spike | B §8.4 generic, §11.3 | the only route to smooth video under a busy guest in a browser without a second guest GPU worker |
| 14 | Tier-2 object family (renderer, track, time actions) reserved in B's shape, not built in v0 | B §3.8 | mse-eme §3.3 concluded "one renderer object"; build after 13 proves the layer |

### 5.2 Contradictions with the research, or claims it does not support

1. A §12.3, B §12.4, C §12.3: "0 CPU copies, 1 GPU blit" for the in-tab path
   is given as the result. The research tags it [I] twice (output-sync §2.1
   table; webcodecs §5.2) and "not verified" after a worker hop (webcodecs
   §5.3). All three do gate it.
2. A §8.1: "Both research threads ... reached the same conclusion" about a
   media worker. prior-art Open question 1, webcodecs Open question 1 and
   nauta-consumer Open question 6 leave it open; siblings Implication 11
   expects a hybrid with "frames claimed in the GPU-owning worker".
3. A §6.6: "the blit replaces a plane upload it does today": contradicted by
   the same section's table (1 upload + 1 blit).
4. A §13 G1: a 250 ms stall is presented as the robustness test; the measured
   stall is 0.44-0.99 s (PLAN:269).
5. B §8.4 and §2.4: "the browser may promote it to an overlay (MSE §3.2)":
   that cell is [I] in mse-eme §3.2, and nothing covers a transparent canvas
   above the element.
6. B §2.4 power row: Layer saves power. No measurement exists (B says so);
   apple §6.4 and windows §6.4 are [I] on overlays.
7. C §9.2: cpal on macOS, against apple §7 [V] and apple Implication 16.
8. C §11: the compositor-thread fix is "already served" by v0. In a browser
   it also needs GPU objects in a worker the compositor can reach (siblings
   §7 [V]), and in every host it needs more than 0.4 s of buffered input
   (section 3).
9. A §7.4, C §7.4 (via output-sync §5.2): resume on `pointerdown`. The
   research verified that the listener exists (`GUI/js/gui_page.js:1228`),
   not that every browser counts that event as activation for
   `AudioContext.resume()`; touch `pointerdown` is not an activation event in
   the HTML model [J]. Use `keydown`, `mousedown`, `pointerup`, `touchend`.
10. B §8.2, C §3.7: `copyTo` directly into the guest's shared memory is
    supported by the IDL only (webcodecs §3.3); issue #955 concerns exactly
    its background-queue behaviour.
11. Not a contradiction, a gap in all three: webcodecs §6.3 lists an open
    Chrome bug, "`VideoDecoder` throttled 5 to 10 times" on 144 Hz+ displays.
    None of the designs mentions it; it hits the in-tab bar directly on such
    displays and argues for keeping a non-WebCodecs browser path (B's element
    backend) reachable.

### 5.3 Decisions only the owner can make

1. Is in-tab Safari part of the v0 bar? JSPI there is unknown; without it no
   design shows video through WebGPU. Options: Chrome-only bar / Safari
   required (then a JSPI probe is experiment 1 and may force a non-WebGPU
   presentation path).
2. Does v0 build any host-presented path? Options: none (A, C) / a minimal
   generic layer (graft 13) / B's full tier 2 with element and AVFoundation
   backends.
3. Will Nauta's shared GPU owner worker become the default in-tab? It decides
   where decoders live and whether JSPI sits on the per-frame path. Options:
   yes (decoders may co-locate, no JSPI per frame) / no (guest-owned device,
   one suspension per frame, no compositor-thread video in the tab).
4. First native GPU form on macOS: RGBA blit (universal, hides YUV from
   Graphite) / plane import (no extra pass, more wasmer-webgpu surface) /
   both with the blit as fallback. And on which host first: wgpu / Dawn.
5. Default policy on Windows and Linux: in-process hardware decode allowed
   (A, B) / denied until a helper process exists (C).
6. Power target: within 1.3x of Chrome is acceptable for v0 (A) / parity is
   required (then a layer is required).
7. Encoders in the v0 header and headless host (B, C) / reserved (A). Under
   this lens they only delay M1.
8. wasmer-webgpu's strict import rule: accept release coupling / move the
   media imports to a leniently stubbed module (B risk 16).

### 5.4 Gating experiments, in order

Each kills or reshapes something if it fails. 1-4 come before any spec.

1. **Topology probe (2 days).** Chrome and Safari 26+. (a) Is
   `WebAssembly.Suspending` present. (b) Can a worker that runs no guest
   instantiate the SDK module on the shared memory, write a record and wake a
   guest parked in `wguiInstanceWaitEvents` without JSPI; median wake under
   1 ms (B S5, A G0 day 1). (c) Does a suspending import called from the
   render path ever sit under a JS frame in Nauta's NAPI build [J]. Fail (a)
   on Safari: decision 1. Fail (b): records need JSPI; A's, B's and C's
   section 8 all change.
2. **Browser frame hop (1 week).** Merge A G0, B S3, C M0a. Three topologies:
   media worker -> guest-owned device through JSPI; media worker -> shared
   GPU owner; decoder inside the GPU owner. 1080p60 and 2160p60, Chrome and
   Safari 26. Pass: at most 0.5 % missed refreshes over 5 min; output-to-copy
   p95 at most 2-4 ms; blit time within 10 % of same-worker; total browser
   CPU at most 1.3x `<video>`. Add a synthetic 1 s busy loop every 5 s in the
   guest worker and record frozen time and frames pinned. Also: 100 seeks
   (`reset` + `configure` cost, A risk 4); `copyTo` into shared memory.
3. **Browser audio clock and starvation (1 week).** A G1, hardened: feeder
   stalled 1 s every 5 s; ring 500 ms against 2 s; guest pump against a
   host-side decoder-to-output link; flash-and-beep offset mean within 20 ms,
   deviation at most 5 ms wired, within 40 ms after a Bluetooth switch;
   hidden tab 10 min; Chrome and Safari (worklet reading the shared memory,
   `outputLatency` present or not, resume on which gesture events).
4. **wgpu Metal IOSurface chain (3 days).** A M4, B S4, C M0b, both
   consumers: host blit to RGBA and guest plane import. Pixel match within
   1/255 for BT.601/709 limited/full; 10 min without a recycled surface;
   whole-process CPU for each on Nauta's 1080p60 clip and at 2160p60. Decides
   decision 4.
5. **Stall survival (1 week, after 2).** Minimal host-presented layer:
   browser generic presenter under a transparent guest canvas; macOS layer
   under a non-opaque `CAMetalLayer` in a winit view (B S2). Pass: at most
   2 frames dropped per 1 s stall; hole and video within one frame during a
   60 Hz scroll; CPU and GPU-process CPU compared with the Frames path.
   Decides decision 2 and whether B's power claim stands.
6. **Element pipeline (only if decision 2 picks full tier 2).** B S1, plus
   Safari gesture behaviour and total browser CPU.
7. **Frame budgets per backend.** Hold N frames and feed until output stops
   on VideoToolbox, Chrome, Safari (then MFT, VA-API) (prior-art Open
   question 7). Sets `maxOpen` and the in-flight rule.
8. **Windows, before its milestone (2 days).** D3D11-written shareable NV12
   read on wgpu's D3D12 queue without fences, burnt-in frame counter, 60 and
   120 fps, Intel/AMD/NVIDIA (windows Open question 5). Fail: CPU planes
   stay the Windows path.
9. **Linux, before its milestone.** VA-API read-back cost at 1080p60 and
   2160p60; single-plane dmabuf import with wgpu 30 on iHD and Mesa (linux
   Open question 1).

---

## 6. Which reaches the bar soonest, which has the best ceiling

- **Soonest: A.** Two weeks of spikes, a 43-function spec without encoders,
  macOS with sound at M2 on code that exists, browser at M3. It reaches
  "1080p60 with sound, steady state" first on both first hosts. It does not
  reach "smooth during YouTube's boot" without guest work (M5) and the
  grafts of section 5.1 rows 5-7.
- **C** is the same pipeline with a better hand-off and no audio gate; it
  reaches Chrome at M2 and macOS at M3, then spends M4 on codec modules
  before Windows and Linux. Under this lens its extra work buys nothing.
- **Best ceiling: B**, on three counts the research supports in direction if
  not in number: sound and video independent of the guest, plane import
  natively, a path to system composition. It is last to a first frame because
  M1 must carry both tiers.
- **Recommended shape:** A's scope and gates as v0; C's export contract; B's
  `WriteData`, requestable queues and plane import; the decoder-to-output
  link; B's layer in its generic form as the first tier-2 increment once
  experiment 5 passes; B's renderer reserved in B's shape.
