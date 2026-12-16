# Crate Index: `wasix-v1-types` (`vendor/wasmer-next/lib/wasix/v1-types`)

- **Source tree:** `wasmer-next` · **Files:** `8` · **Lines:** `5327` · **Functions:** `265` (`23` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/asyncify.rs` | 12 | 0 (0) | — | — |
| `src/lib.rs` | 9 | 0 (0) | `asyncify` | — |
| `src/types.rs` | 301 | 3 (2) | `panics` | Wasmer's WASI types implementation. |
| `src/wasi/bindings.rs` | 3982 | 185 (13) | `unsafe` | — |
| `src/wasi/bindings_manual.rs` | 412 | 34 (4) | `unsafe` | expects a single right, returns None if out of bounds or > 1 bit set |
| `src/wasi/mod.rs` | 53 | 3 (0) | — | Gives a type from `bitflags::bitflags!` the `Debug` output, and with |
| `src/wasi/wasix_manual.rs` | 523 | 40 (4) | `unsafe` | Thread local key |
| `src/wasix/mod.rs` | 35 | 0 (0) | — | Represents the memory layout of the parts that the thread itself uses |
