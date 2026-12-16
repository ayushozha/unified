# wasmer-media: research behind the design (2026-11-11)

The design is `docs/plans/wasmer-media.md`. This directory holds the evidence
it cites. Nothing here is a plan; where a report and the design disagree, the
design is the later text.

## What is here

| Path | What it is |
|---|---|
| `siblings.md` | House style of wasmer-gui, wasmer-webgpu and wasmer-napi |
| `nauta-consumer.md` | Nauta's media stack today and what it needs |
| `webcodecs.md` | The WebCodecs API in depth, and browser support |
| `mse-eme-sites.md` | MSE, EME, and what YouTube, TikTok and others require |
| `apple.md` | First pass on VideoToolbox, AVFoundation, CoreAudio (from headers) |
| `windows.md` | Media Foundation, D3D11 and D3D12 video, WASAPI |
| `linux-android-software.md` | VA-API, Vulkan Video, software codecs, licensing |
| `prior-art-apis.md` | Chromium, Firefox, MediaCodec, FFmpeg, SDL and others |
| `output-sync.md` | Frames into WebGPU, audio output, clocks and sync |
| `videotoolbox/` | Second pass on Apple: five reports with probes that were run |
| `videotoolbox/probes/` | The probe sources (Objective-C, C, Rust, Python) |
| `emscripten/` | How Emscripten, SDL, OpenAL and Nauta's Emscripten build handle audio, frames and pacing |
| `panel/design-{a,b,c}.md` | Three complete competing designs |
| `panel/judge-{abi,perf,risk}.md` | Three adversarial judgements of them |

## How to read it

- **Tags.** `[V]` means read in a primary source or measured, with the
  citation beside it. `[I]` means inferred. In `videotoolbox/`, `[V-run]`
  means observed in a probe and `[V-hdr]` means read in an SDK header.
- **Verification sections.** Each `videotoolbox/` report ends with a
  "Verification (independent pass)" section written by a second reviewer who
  rebuilt and re-ran the probes. Where it disagrees with the text above it,
  the verification is right.
- **One machine.** Every probe result is from one Mac (M5 Max, macOS 27.0).
- **`$SCRATCH`** in a citation is a temporary directory that is not part of
  this repository. `$SCRATCH/refs/webgpu` and `$SCRATCH/refs/gui` were
  read-only checkouts of wasmerio/webgpu at `c65e1e3` and wasmerio/gui at
  `41dac65`; `~/Development/napi` was wasmerio/napi at `b127dc6`.
- **A side effect to know about.** One probe
  (`videotoolbox/probes/surface/p4_frameproc.m`) very likely caused macOS to
  download Apple's super-resolution model by instantiating its configuration.
  That part of the probe is now gated; see `videotoolbox/surface.md` §0.

## How it was produced

Parallel research agents wrote the nine reports, then three wrote competing
designs and three judged them. The VideoToolbox and Emscripten passes followed
owner requests. The design document was then reviewed by four more reviewers
against this evidence, and corrected.
