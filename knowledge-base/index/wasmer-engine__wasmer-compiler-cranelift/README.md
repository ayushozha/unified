# Crate Index: `wasmer-compiler-cranelift` (`vendor/wasmer-engine/lib/compiler-cranelift`)

- **Source tree:** `wasmer-engine` · **Files:** `21` · **Lines:** `11748` · **Functions:** `316` (`152` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/abi.rs` | 353 | 17 (9) | `panics` | Native return-value ABI lowering for Cranelift. |
| `src/address_map.rs` | 41 | 1 (1) | `panics` | — |
| `src/compiler.rs` | 574 | 17 (2) | `tables`, `panics` | Support for compiling with Cranelift. |
| `src/config.rs` | 410 | 32 (16) | `tables`, `panics` | Callbacks to the different Cranelift compilation phases. |
| `src/debug/address_map.rs` | 34 | 0 (0) | — | Data structures to provide transformation of the source |
| `src/debug/mod.rs` | 4 | 0 (0) | — | — |
| `src/eh.rs` | 381 | 10 (1) | `panics` | Helpers for generating DWARF LSDA data for Cranelift-compiled functions. |
| `src/elf.rs` | 486 | 17 (2) | `panics` | Emission of per-function relocatable ELF objects for the experimental |
| `src/func_environ.rs` | 2832 | 117 (59) | `panics` | — |
| `src/heap.rs` | 106 | 0 (0) | — | Heaps to implement WebAssembly linear memories. |
| `src/lib.rs` | 89 | 0 (0) | — | A WebAssembly `Compiler` implementation using Cranelift. |
| `src/table.rs` | 115 | 2 (2) | — | Size of a WebAssembly table, in elements. |
| `src/trampoline/dynamic_function.rs` | 165 | 1 (1) | `panics` | A trampoline generator for calling dynamic host functions from Wasm. |
| `src/trampoline/function_call.rs` | 150 | 1 (1) | `panics` | A trampoline generator for calling Wasm functions easily. |
| `src/trampoline/mod.rs` | 10 | 0 (0) | — | — |
| `src/translator/code_translator/bounds_checks.rs` | 344 | 6 (1) | — | Implementation of Wasm to CLIF memory access translation. |
| `src/translator/code_translator.rs` | 4118 | 34 (6) | `globals`, `panics` | This module contains the bulk of the interesting code performing the translation between |
| `src/translator/func_state.rs` | 655 | 43 (38) | `panics` | WebAssembly module and function translation state. |
| `src/translator/func_translator.rs` | 677 | 8 (3) | `panics` | Standalone WebAssembly to Cranelift IR translator. |
| `src/translator/mod.rs` | 19 | 0 (0) | — | Tools for translating wasm function bytecode to Cranelift IR. |
| `src/translator/translation_utils.rs` | 185 | 10 (10) | `panics` | Helper functions and structures for the translation. |
