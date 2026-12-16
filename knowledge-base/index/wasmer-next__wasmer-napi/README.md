# Crate Index: `wasmer-napi` (`vendor/wasmer-next/lib/napi`)

- **Source tree:** `wasmer-next` · **Files:** `26` · **Lines:** `39139` · **Functions:** `1566` (`501` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/bin/napi_wasmer.rs` | 407 | 11 (0) | `panics` | — |
| `src/budget.rs` | 2515 | 132 (29) | `unsafe`, `mmap-cow`, `tables`, `locks`, `panics` | Cross-VM resource accounting for the N-API (`imports`) provider. |
| `src/cli.rs` | 586 | 29 (5) | `panics` | The standalone runner: runs a WASIX guest that imports N-API in a |
| `src/ctx.rs` | 1325 | 67 (41) | `unsafe`, `tables`, `locks`, `panics` | Unified cross-VM memory budget (bytes): guest wasm linear memory plus, |
| `src/env.rs` | 1225 | 46 (28) | `unsafe`, `locks`, `panics` | — |
| `src/extension.rs` | 357 | 15 (4) | `asyncify`, `panics` | N-API as an instance extension. |
| `src/guest/abi.rs` | 732 | 16 (11) | — | — |
| `src/guest/callback.rs` | 699 | 30 (3) | `unsafe`, `tables`, `panics` | The error that ended a guest callback and that its guest must unwind |
| `src/guest/callback_cache.rs` | 400 | 20 (6) | `panics` | Validated native callback dispatch, with generic compatibility fallback. |
| `src/guest/callback_js.rs` | 789 | 22 (9) | `unsafe`, `panics` | A value-handle ID reserved for callbacks which arrived while the guest was |
| `src/guest/compat.rs` | 554 | 18 (5) | `unsafe`, `panics` | The deprecated guest API (the contextify imports and version 1 of the |
| `src/guest/drive.rs` | 332 | 14 (1) | `unsafe`, `panics` | Runs a guest call to completion on the thread that makes it. |
| `src/guest/import.rs` | 153 | 6 (3) | — | Registers the N-API handlers that can run JavaScript. |
| `src/guest/imports.rs` | 163 | 3 (2) | `panics` | The names of the imports both backends provide besides the N-API functions |
| `src/guest/mod.rs` | 156 | 7 (4) | `unsafe` | — |
| `src/guest/napi.rs` | 5826 | 220 (3) | `unsafe`, `panics` | — |
| `src/guest/napi_js.rs` | 6199 | 229 (3) | `unsafe`, `panics` | — |
| `src/guest/util.rs` | 1105 | 50 (29) | `unsafe`, `locks`, `panics` | Bytes charged to [`Pool::HostTransient`] for host copies of guest memory, |
| `src/guest/util_js.rs` | 991 | 49 (22) | `unsafe`, `panics` | — |
| `src/guest_heap.rs` | 1350 | 48 (17) | `unsafe`, `locks`, `panics` | Host-side allocator over guest linear memory. |
| `src/id_hash.rs` | 61 | 6 (0) | — | Hashing for maps keyed by ids the provider allocates itself (environments, |
| `src/lane.rs` | 792 | 44 (9) | `unsafe`, `locks`, `panics` | Embedder-managed V8 background lanes. |
| `src/lib.rs` | 292 | 9 (7) | `unsafe`, `locks` | — |
| `src/message.rs` | 219 | 11 (6) | `unsafe`, `locks`, `panics` | Ownership and memory of the messages a context's environments send each |
| `src/snapi.rs` | 1164 | 233 (233) | `unsafe` | — |
| `src/snapi_js.rs` | 10747 | 231 (21) | `unsafe`, `locks`, `panics` | wasm-bindgen backed implementation of the private `snapi_bridge_*` ABI. |
