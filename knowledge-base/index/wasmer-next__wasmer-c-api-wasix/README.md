# Crate Index: `wasmer-c-api-wasix` (`vendor/wasmer-next/lib/c-api-wasix`)

- **Source tree:** `wasmer-next` · **Files:** `8` · **Lines:** `4997` · **Functions:** `87` (`29` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/lib.rs` | 37 | 0 (0) | `unsafe` | Wasmer C API library with WASI. |
| `src/macros.rs` | 266 | 7 (4) | `unsafe` | — |
| `src/unstable.rs` | 190 | 1 (0) | `unsafe`, `panics` | Unstable non-standard Wasmer-specific API that contains more WASI |
| `src/wasi/canonical.rs` | 281 | 7 (5) | `locks`, `panics` | Canonical WASI configuration and instance handles, independent of retirement ownership. |
| `src/wasi/entry.rs` | 74 | 5 (3) | `asyncify` | One call into the initialized starts of WASI environments, as a WASIX v2 host entry. |
| `src/wasi/layer.rs` | 217 | 14 (5) | `unsafe`, `panics` | The WASI layer on one C API store: the store's hooks, and the executor that host work and |
| `src/wasi/mod.rs` | 3139 | 27 (4) | `unsafe`, `panics` | Unofficial API for WASI integrating with the standard Wasm C API. |
| `src/wasi/native.rs` | 793 | 26 (8) | `unsafe`, `panics` | The WASI environment of a native store. Configuration and the process stay outside the store. |
