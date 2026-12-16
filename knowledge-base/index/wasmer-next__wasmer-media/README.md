# Crate Index: `wasmer-media` (`vendor/wasmer-next/lib/media`)

- **Source tree:** `wasmer-next` · **Files:** `9` · **Lines:** `6319` · **Functions:** `193` (`19` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/abi.rs` | 1809 | 0 (0) | — | Types and import signatures for the wasm32 wire ABI. |
| `src/browser.rs` | 388 | 15 (1) | `panics` | Media in a browser: guests get the page's media host (`browser/`), WebCodecs decoders |
| `src/extension.rs` | 89 | 6 (1) | — | Media as an instance extension. |
| `src/headless/audio.rs` | 1137 | 22 (3) | `panics` | — |
| `src/headless.rs` | 1133 | 20 (1) | `locks`, `panics` | Deterministic native video host for exercising the guest ABI. |
| `src/lib.rs` | 26 | 0 (0) | — | Host import definitions for WASIX media guests. |
| `src/runtime.rs` | 364 | 17 (8) | `locks`, `panics` | Registration of the media import module in a native Wasmer instance. |
| `src/wire.gen.rs` | 1289 | 102 (0) | — | — |
| `src/wire.rs` | 84 | 11 (5) | `panics` | Little-endian Wasm wire encoding. Callers validate the slice length first. |
