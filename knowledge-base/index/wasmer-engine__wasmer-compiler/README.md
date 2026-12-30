# Crate Index: `wasmer-compiler` (`vendor/wasmer-engine/lib/compiler`)

- **Source tree:** `wasmer-engine` · **Files:** `42` · **Lines:** `10290` · **Functions:** `504` (`227` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/abi.rs` | 228 | 6 (4) | — | Shared WebAssembly return-value ABI classification. |
| `src/artifact_builders/artifact_builder.rs` | 188 | 14 (5) | `panics` | Define `ArtifactBuild` to allow compiling and instantiating to be |
| `src/artifact_builders/mod.rs` | 6 | 0 (0) | — | Generic Artifact abstraction for Wasmer Engines. |
| `src/compiler/buckets/tests.rs` | 75 | 3 (0) | — | — |
| `src/compiler/buckets.rs` | 55 | 1 (1) | — | Deterministic grouping for parallel code generation. |
| `src/compiler.rs` | 959 | 50 (5) | `tables`, `locks`, `panics` | This module mainly outputs the `Compiler` trait that custom |
| `src/constants.rs` | 82 | 0 (0) | — | Least Exact Float (32 bits) greater-than-or-equal-to i32::MIN when rounding towards zero. |
| `src/dwarf.rs` | 511 | 25 (6) | — | DWARF / `.eh_frame` emission helpers shared by the object-based compiler |
| `src/elf.rs` | 305 | 8 (8) | — | Helpers shared by the object-based compiler backends (Cranelift and |
| `src/engine/artifact.rs` | 1169 | 51 (22) | `unsafe`, `mmap-cow`, `locks`, `panics` | Define `Artifact`, based on `ArtifactBuild` |
| `src/engine/builder.rs` | 83 | 8 (8) | — | The Builder contents of `Engine` |
| `src/engine/error.rs` | 63 | 0 (0) | — | The WebAssembly possible errors |
| `src/engine/inner.rs` | 793 | 59 (35) | `unsafe`, `locks`, `panics` | — |
| `src/engine/mapped_binary.rs` | 1140 | 38 (12) | `unsafe`, `mmap-cow`, `locks`, `panics` | Keep the thread-local permission change inside a synchronous scope. |
| `src/engine/mod.rs` | 36 | 0 (0) | — | The Wasmer Engine. |
| `src/engine/resolver.rs` | 337 | 6 (2) | `unsafe`, `panics` | Custom resolution for external references. |
| `src/engine/trap/frame_info.rs` | 226 | 7 (4) | `locks`, `panics` | Backtrace and trap information for compiled native modules. |
| `src/engine/trap/mod.rs` | 8 | 0 (0) | — | — |
| `src/engine/trap/stack.rs` | 92 | 3 (2) | `panics` | Given a `Trap`, this function returns the Wasm trace and the trap code. |
| `src/engine/tunables.rs` | 465 | 48 (9) | `unsafe`, `globals`, `tables` | An engine delegates the creation of memories, tables, and globals |
| `src/engine/unwind/dummy.rs` | 19 | 2 (2) | — | Module for Dummy unwind registry. |
| `src/engine/unwind/mod.rs` | 12 | 0 (0) | — | — |
| `src/engine/unwind/systemv/compact_unwind/mod.rs` | 154 | 7 (7) | `unsafe`, `locks`, `panics` | Holds a description of the object-format-header (if any) and unwind info |
| `src/engine/unwind/systemv.rs` | 340 | 16 (3) | `unsafe`, `panics` | Module for System V ABI unwind registry. |
| `src/lib.rs` | 82 | 0 (0) | — | The `wasmer-compiler` crate provides the necessary abstractions |
| `src/misc.rs` | 219 | 8 (4) | — | A common functionality used among various compilers. |
| `src/progress.rs` | 55 | 3 (3) | — | Shared helpers for reporting compilation progress across the different backends. |
| `src/serialize.rs` | 61 | 6 (6) | `unsafe` | Serialization of compilation metadata embedded in native artifacts. |
| `src/source_map.rs` | 286 | 8 (5) | `panics` | Index of an interned source file name in a [`WasmSourceMap`]. |
| `src/target_object.rs` | 97 | 1 (1) | — | Target object formats shared by compilation and artifact loading. |
| `src/traits.rs` | 92 | 16 (2) | — | Generic Artifact abstraction for Wasmer Engines. |
| `src/translator/environ.rs` | 502 | 50 (42) | `panics` | Contains function data: bytecode and its offset in the module. |
| `src/translator/error.rs` | 57 | 4 (2) | `panics` | Return an `Err(WasmError::Unsupported(msg))` where `msg` the string built by calling `format!` |
| `src/translator/middleware.rs` | 326 | 23 (3) | `panics` | The middleware parses the function binary bytecodes and transform them |
| `src/translator/mod.rs` | 36 | 1 (1) | — | This module defines the parser and translator from wasmparser |
| `src/translator/module.rs` | 244 | 3 (2) | — | Translation skeleton that traverses the whole WebAssembly module and call helper functions |
| `src/translator/sections.rs` | 614 | 20 (15) | `panics` | Helper functions to gather information for each of the non-function sections of a |
| `src/translator/state.rs` | 149 | 9 (6) | — | Map of signatures to a function's parameter and return types. |
| `src/types/address_map.rs` | 45 | 0 (0) | — | Data structures to provide transformation of the source |
| `src/types/function.rs` | 25 | 0 (0) | — | A `Compilation` contains the compiled function bodies for a WebAssembly |
| `src/types/mod.rs` | 6 | 0 (0) | — | Types for compilation. |
| `src/types/module.rs` | 48 | 0 (0) | — | Types for modules. |
