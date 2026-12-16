# Crate Index: `wlk-syscalls` (`vendor/wasmer-next/wlk/crates/syscalls`)

- **Source tree:** `wasmer-next` · **Files:** `12` · **Lines:** `23720` · **Functions:** `1026` (`135` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/caller.rs` | 345 | 32 (24) | `dlopen`, `locks`, `panics` | Host-only metadata copied from the exact completion selected by `waitid`. |
| `src/control.rs` | 958 | 79 (32) | `locks` | The execution-layer cause of an invocation ending abruptly. |
| `src/cputime.rs` | 318 | 29 (17) | — | Process accounting between the execution layer and the kernel: the CPU time each task is |
| `src/descriptors.rs` | 132 | 12 (12) | — | Operation-scoped descriptor identity and opaque per-slot metadata. Providers interpret |
| `src/dynamic.rs` | 54 | 4 (0) | `dlopen` | Borrowed engine authority for the four existing loader imports. |
| `src/function.rs` | 100 | 9 (0) | — | Engine-free function authority borrowed by one import invocation. |
| `src/future.rs` | 194 | 14 (1) | `panics` | Immediate results and borrowed, deliberately non-Send syscall continuations. |
| `src/generated.rs` | 19702 | 699 (7) | `mmap-cow`, `dlopen`, `asyncify` | — |
| `src/lib.rs` | 67 | 0 (0) | `mmap-cow`, `dlopen` | The `Syscalls` trait with one immediate-or-deferred method per syscall, the request enum, the `Layered` adapte |
| `src/loader.rs` | 1101 | 90 (29) | `unsafe`, `locks`, `panics` | Engine-free admission and store rendezvous for an mm's loader transaction. |
| `src/memory.rs` | 702 | 56 (13) | `unsafe`, `mmap-cow`, `asyncify`, `locks` | Boxed future without a `Send` bound; wasmer's async host calls are not `Send`. |
| `src/result.rs` | 47 | 2 (0) | — | Why a syscall did not produce a value. |
