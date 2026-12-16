# Crate Index: `wasix-codegen` (`vendor/wasmer-next/lib/wasix/codegen`)

- **Source tree:** `wasmer-next` · **Files:** `13` · **Lines:** `6146` · **Functions:** `310` (`87` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/abi.rs` | 889 | 61 (11) | `panics` | [`Model`] -> Rust source for `wlk-abi`: guest types, constants and syscall metadata. |
| `src/annot.rs` | 295 | 22 (9) | `panics` | Doc-comment annotations (`@name` / `@name(args)` lines). |
| `src/c.rs` | 709 | 25 (5) | `panics` | [`Model`] -> C glue for libc2 (the musl fork). |
| `src/c_ext.rs` | 330 | 14 (1) | `panics` | [`Model`] -> libc2's extension header (`arch/<arch>/wasixv2_ext.h`): the namespace's |
| `src/exec.rs` | 391 | 8 (1) | `dlopen`, `panics` | [`Model`] -> Rust source for `wasix-exec`: the import module name, `imports()` and one async |
| `src/format.rs` | 39 | 1 (1) | — | Output formatting. |
| `src/ir.rs` | 562 | 24 (23) | `panics` | Backend-independent model of the wasixv2 definitions. |
| `src/lib.rs` | 50 | 4 (4) | — | Build-time generator. From the single syscall table (annotated WIT in `wit/`) it emits the |
| `src/main.rs` | 117 | 4 (0) | — | Generates wasixv2 bindings from the annotated WIT definitions. |
| `src/parse.rs` | 1530 | 68 (2) | `panics` | WIT (via wit-parser) -> [`Model`]. |
| `src/rust.rs` | 130 | 12 (12) | `unsafe` | Helpers shared by the Rust backends ([`crate::abi`], [`crate::syscalls`], [`crate::exec`]). |
| `src/shape.rs` | 358 | 18 (15) | `panics` | Shapes each WIT function into the `Syscalls` method the [`crate::syscalls`] and |
| `src/syscalls.rs` | 746 | 49 (3) | `panics` | [`Model`] -> Rust source for `wlk-syscalls`: the `Syscalls` trait with one immediate-or-deferred method |
