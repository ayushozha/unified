# Crate Index: `wasmer-types` (`vendor/wasmer-engine/lib/types`)

- **Source tree:** `wasmer-engine` · **Files:** `31` · **Lines:** `8454` · **Functions:** `557` (`343` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/entity/boxed_slice.rs` | 336 | 26 (12) | `unsafe`, `panics` | Boxed slices for `PrimaryMap`. |
| `src/entity/iter.rs` | 128 | 12 (3) | — | A double-ended iterator over entity references and entities. |
| `src/entity/keys.rs` | 62 | 4 (1) | — | A double-ended iterator over entity references. |
| `src/entity/mod.rs` | 90 | 10 (2) | — | A type wrapping a small integer index should implement `EntityRef` so it can be used as the key |
| `src/entity/packed_option.rs` | 172 | 20 (7) | `panics` | Compact representation of `Option<T>` for types with a reserved value. |
| `src/entity/primary_map.rs` | 499 | 44 (23) | `unsafe`, `panics` | Densely numbered entity references as mapping keys. |
| `src/entity/secondary_map.rs` | 373 | 29 (16) | — | Densely numbered entity references as mapping keys. |
| `src/error.rs` | 336 | 9 (1) | `mmap-cow`, `panics` | The WebAssembly possible errors |
| `src/exception.rs` | 3 | 0 (0) | — | Special exception tag value used for catch_all clauses. |
| `src/features.rs` | 752 | 34 (20) | — | A WebAssembly feature that [`Features`] can enable. |
| `src/indexes.rs` | 385 | 2 (2) | — | Helper functions and structures for the translation. |
| `src/initializers.rs` | 137 | 13 (1) | `panics` | A WebAssembly table initializer. |
| `src/lib.rs` | 171 | 0 (0) | — | This are the common types and utility tools for using WebAssembly |
| `src/libcalls.rs` | 353 | 2 (1) | — | The name of a runtime library routine. |
| `src/memory.rs` | 155 | 12 (3) | `unsafe` | Implementation styles for WebAssembly linear memory. |
| `src/module.rs` | 858 | 58 (44) | `panics` | Data structure for representing WebAssembly modules in a |
| `src/module_hash.rs` | 77 | 8 (6) | `panics` | The hash of a WebAssembly module. |
| `src/progress.rs` | 145 | 12 (11) | — | Types used to report and handle compilation progress. |
| `src/stack/frame.rs` | 97 | 6 (6) | — | Description of a frame in a backtrace. |
| `src/stack/mod.rs` | 10 | 0 (0) | — | Types for the stack tracing / frames. |
| `src/stack/sourceloc.rs` | 74 | 6 (3) | — | Source locations. |
| `src/stack/trap.rs` | 17 | 0 (0) | — | Types for traps. |
| `src/store_id.rs` | 171 | 7 (1) | `locks`, `panics` | Unique ID to identify a context. |
| `src/table.rs` | 28 | 1 (1) | — | Implementation styles for WebAssembly tables. |
| `src/target.rs` | 235 | 11 (8) | — | Target configuration |
| `src/trapcode.rs` | 206 | 4 (1) | — | Trap codes describing the reason for a trap. |
| `src/types.rs` | 1099 | 65 (42) | `panics` | A list of all possible value types in WebAssembly. |
| `src/units.rs` | 273 | 20 (6) | `panics` | WebAssembly page sizes are fixed to be 64KiB. |
| `src/utils.rs` | 5 | 1 (1) | — | Check if the provided bytes are wasm-like |
| `src/value.rs` | 226 | 17 (6) | `unsafe` | Raw representation of a WebAssembly value. |
| `src/vmoffsets.rs` | 981 | 124 (115) | `panics` | Offsets and sizes of various structs in wasmer-vm's vmcontext |
