# Crate Index: `wasmer-c-api` (`vendor/wasmer-engine/lib/c-api`)

- **Source tree:** `wasmer-engine` · **Files:** `46` · **Lines:** `11765` · **Functions:** `214` (`53` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/error.rs` | 161 | 2 (2) | `unsafe` | Utilities to read errors. |
| `src/lib.rs` | 37 | 0 (0) | `unsafe` | Wasmer C API. |
| `src/tracing.rs` | 311 | 14 (1) | `unsafe`, `locks`, `panics` | Utilities to set up tracing and logging. |
| `src/wasm_c_api/engine/config/mod.rs` | 119 | 1 (0) | `unsafe` | — |
| `src/wasm_c_api/engine/config/sys.rs` | 216 | 3 (3) | `unsafe`, `panics` | Configuration specific for `sys` (Cranelift, LLVM, Singlepass) engines. |
| `src/wasm_c_api/engine/config/v8.rs` | 39 | 2 (2) | — | Configuration specific for the `v8` engine. |
| `src/wasm_c_api/engine/mod.rs` | 288 | 3 (0) | `unsafe`, `panics` | Kind of engines that can be used by the store. |
| `src/wasm_c_api/externals/function.rs` | 663 | 9 (1) | `unsafe`, `locks` | — |
| `src/wasm_c_api/externals/global.rs` | 326 | 5 (1) | `unsafe`, `globals` | — |
| `src/wasm_c_api/externals/memory.rs` | 128 | 1 (1) | `unsafe` | — |
| `src/wasm_c_api/externals/mod.rs` | 300 | 10 (6) | `unsafe` | The extension that created an import, such as a WASI environment. |
| `src/wasm_c_api/externals/table.rs` | 181 | 4 (1) | `unsafe`, `tables` | Builds the [`Value`] to store into a table slot from a caller-provided |
| `src/wasm_c_api/function_env.rs` | 71 | 3 (2) | `unsafe` | — |
| `src/wasm_c_api/imports.rs` | 4 | 0 (0) | — | Host imports for guests that import the WebAssembly C API. |
| `src/wasm_c_api/instance.rs` | 611 | 8 (0) | `unsafe`, `panics` | Opaque type representing a WebAssembly instance. |
| `src/wasm_c_api/macros.rs` | 323 | 7 (4) | `unsafe` | — |
| `src/wasm_c_api/mod.rs` | 371 | 0 (0) | — | Implementation of the [official WebAssembly C |
| `src/wasm_c_api/module.rs` | 990 | 6 (0) | `unsafe` | Opaque type representing a WebAssembly module. |
| `src/wasm_c_api/store.rs` | 1427 | 64 (12) | `unsafe`, `panics` | The store is held by a caller that did not lend it, so it cannot be |
| `src/wasm_c_api/trap.rs` | 224 | 3 (0) | `unsafe` | Create a new trap message. |
| `src/wasm_c_api/types/export.rs` | 49 | 2 (0) | `unsafe` | — |
| `src/wasm_c_api/types/extern_.rs` | 309 | 11 (1) | `unsafe` | — |
| `src/wasm_c_api/types/frame.rs` | 128 | 3 (0) | `unsafe`, `panics` | — |
| `src/wasm_c_api/types/function.rs` | 114 | 5 (3) | `unsafe`, `panics` | — |
| `src/wasm_c_api/types/global.rs` | 86 | 3 (3) | `unsafe` | — |
| `src/wasm_c_api/types/import.rs` | 66 | 2 (0) | `unsafe` | — |
| `src/wasm_c_api/types/memory.rs` | 84 | 3 (3) | `unsafe` | — |
| `src/wasm_c_api/types/mod.rs` | 43 | 1 (0) | — | — |
| `src/wasm_c_api/types/mutability.rs` | 57 | 5 (0) | — | — |
| `src/wasm_c_api/types/reference.rs` | 300 | 6 (2) | `unsafe`, `panics` | Implementation of the `wasm_ref_t` reference surface of the wasm-c-api. |
| `src/wasm_c_api/types/table.rs` | 94 | 3 (3) | `unsafe` | — |
| `src/wasm_c_api/types/tag.rs` | 36 | 3 (1) | — | — |
| `src/wasm_c_api/types/value.rs` | 101 | 6 (0) | `unsafe`, `panics` | — |
| `src/wasm_c_api/unstable/engine.rs` | 149 | 2 (0) | `unsafe` | Unstable non-standard Wasmer-specific types for the |
| `src/wasm_c_api/unstable/features.rs` | 465 | 0 (0) | `unsafe` | Unstable non-standard Wasmer-specific API that contains a Features |
| `src/wasm_c_api/unstable/memory.rs` | 429 | 0 (0) | `unsafe` | Unstable non-standard Wasmer-specific extensions to the Wasm C API for |
| `src/wasm_c_api/unstable/middlewares/metering.rs` | 338 | 1 (0) | `unsafe` | Unstable non-standard Wasmer-specific API that contains everything |
| `src/wasm_c_api/unstable/middlewares/mod.rs` | 23 | 0 (0) | — | Unstable non-standard Wasmer-specific types to manipulate module |
| `src/wasm_c_api/unstable/mod.rs` | 10 | 0 (0) | — | — |
| `src/wasm_c_api/unstable/module.rs` | 165 | 0 (0) | `unsafe` | Unstable non-standard Wasmer-specific extensions to the Wasm C API. |
| `src/wasm_c_api/unstable/parser/mod.rs` | 4 | 0 (0) | — | Unstable non-standard Wasmer-specific types about WebAssembly parser. |
| `src/wasm_c_api/unstable/parser/operator.rs` | 1081 | 1 (0) | `panics` | — |
| `src/wasm_c_api/unstable/target_lexicon.rs` | 316 | 0 (0) | `unsafe` | Unstable non-standard Wasmer-specific API that contains everything |
| `src/wasm_c_api/value.rs` | 319 | 10 (1) | `unsafe` | Represents the kind of values. The variants of this C enum is |
| `src/wasm_c_api/version.rs` | 123 | 0 (0) | `unsafe`, `panics` | Get the version of the Wasmer C API. |
| `src/wasm_c_api/wat.rs` | 86 | 2 (0) | `unsafe` | Parses in-memory bytes as either the WAT format, or a binary Wasm |
