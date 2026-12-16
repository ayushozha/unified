# Crate Index: `wasmer-compiler-singlepass` (`vendor/wasmer-engine/lib/compiler-singlepass`)

- **Source tree:** `wasmer-engine` · **Files:** `20` · **Lines:** `41647` · **Functions:** `1974` (`45` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/address_map.rs` | 23 | 1 (1) | — | — |
| `src/arm64_decl.rs` | 376 | 11 (1) | `panics` | ARM64 structures. |
| `src/codegen.rs` | 6224 | 40 (5) | `panics` | — |
| `src/common_decl.rs` | 23 | 2 (2) | — | — |
| `src/compiler.rs` | 488 | 13 (1) | `tables`, `panics` | Support for compiling with Singlepass. |
| `src/config.rs` | 194 | 21 (10) | `tables`, `panics` | Callbacks to the different Cranelift compilation phases. |
| `src/elf.rs` | 141 | 3 (3) | — | — |
| `src/emitter_arm64.rs` | 3086 | 210 (2) | `panics` | — |
| `src/emitter_riscv.rs` | 2064 | 114 (2) | `panics` | RISC-V emitter scaffolding. |
| `src/emitter_x64.rs` | 2269 | 260 (0) | — | Force `dynasm!` to use the correct arch (x64) when cross-compiling. |
| `src/lib.rs` | 41 | 0 (0) | — | A WebAssembly `Compiler` implementation using Singlepass. |
| `src/location.rs` | 77 | 13 (0) | — | — |
| `src/machine.rs` | 2449 | 276 (2) | — | — |
| `src/machine_arm64.rs` | 8298 | 320 (1) | `mmap-cow`, `panics` | — |
| `src/machine_riscv.rs` | 6530 | 313 (4) | `mmap-cow`, `panics` | RISC-V machine scaffolding. |
| `src/machine_x64.rs` | 8261 | 335 (3) | `panics` | — |
| `src/output_reporter.rs` | 306 | 17 (3) | `panics` | Compilation progress reporting binary size in defined chunks. |
| `src/riscv_decl.rs` | 406 | 11 (1) | `panics` | RISC-V structures. |
| `src/unwind.rs` | 130 | 3 (3) | — | — |
| `src/x64_decl.rs` | 261 | 11 (1) | `panics` | X64 structures. |
