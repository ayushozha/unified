# Crate Index: `wasmer-gui-surface` (`vendor/wasmer-next/lib/gui/surface`)

- **Source tree:** `wasmer-next` · **Files:** `5` · **Lines:** `583` · **Functions:** `51` (`10` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/iosurface.rs` | 103 | 13 (2) | `unsafe`, `panics` | Allocates shared pixel storage for macOS producers. |
| `src/lib.rs` | 155 | 11 (0) | — | Host presentation targets shared by Wasmer GUI and renderers. |
| `src/metal_presentation.rs` | 66 | 7 (0) | `unsafe` | Host bridge to a window system that owns a retained Metal scene. |
| `src/presentation_feedback.rs` | 91 | 4 (4) | — | When frames a renderer presented to a window reach the display. |
| `src/presentation_feedback_metal.rs` | 168 | 16 (4) | `unsafe`, `panics` | Metal's part of [`presentation_feedback`](super): a `CAMetalLayer` that |
