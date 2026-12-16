# Crate Index: `zero-copy` (`vendor/wasmer-next/lib/media/docs/research/wasmer-media-2026-11-11/videotoolbox/probes/zero-copy`)

- **Source tree:** `wasmer-next` · **Files:** `6` · **Lines:** `2291` · **Functions:** `101` (`70` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/bin/alternatives.rs` | 293 | 4 (0) | `unsafe`, `panics` | Step (d): the two alternatives to "two plain plane textures". |
| `src/bin/chain.rs` | 309 | 4 (0) | `unsafe`, `panics` | Steps (a)-(c) and (g): an IOSurface-backed NV12 / P010 CVPixelBuffer |
| `src/bin/cost.rs` | 228 | 5 (0) | `unsafe`, `panics` | Step (f): per-frame cost of importing a decoded frame's IOSurface planes |
| `src/bin/lifetime.rs` | 494 | 13 (0) | `unsafe`, `locks`, `panics` | Step (e): lifetime. |
| `src/bin/modes.rs` | 105 | 1 (0) | `panics` | Step (b), the descriptor matrix: which MTLTextureDescriptor usage, storage |
| `src/lib.rs` | 862 | 74 (70) | `unsafe`, `panics` | Shared pieces of the zero-copy spike: the C helper's entry points, a |
