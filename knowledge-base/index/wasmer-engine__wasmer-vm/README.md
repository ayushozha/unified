# Crate Index: `wasmer-vm` (`vendor/wasmer-engine/lib/vm`)

- **Source tree:** `wasmer-engine` · **Files:** `43` · **Lines:** `21974` · **Functions:** `1006` (`451` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/cow_memory/file_image/tests.rs` | 257 | 11 (0) | `unsafe`, `panics` | A private temporary file holding `header` bytes, then `body`. |
| `src/cow_memory/file_image.rs` | 477 | 18 (12) | `unsafe`, `mmap-cow` | Linear memory backed by an immutable file on disk (`AGT-21`). |
| `src/cow_memory/host_view/tests.rs` | 409 | 20 (0) | `unsafe`, `mmap-cow`, `panics` | Page-aligned anonymous host buffer, like a host allocator's large-array path. |
| `src/cow_memory/host_view.rs` | 538 | 25 (21) | `unsafe`, `mmap-cow` | ENG-19: zero-copy host buffers mapped inside a guest's linear memory. |
| `src/cow_memory/linux/dirty.rs` | 270 | 12 (2) | `unsafe`, `panics` | A private file view can only differ from its immutable origin where Linux |
| `src/cow_memory/linux/measurement.rs` | 145 | 3 (0) | `panics` | Run only from benchmarks/wlk/linux_images.py, one fresh kernel per mode. |
| `src/cow_memory/linux/retained/tests.rs` | 177 | 9 (0) | `unsafe`, `panics` | — |
| `src/cow_memory/linux/retained.rs` | 51 | 2 (2) | — | Live snapshots can keep their private pages on the sealed parent mapping. |
| `src/cow_memory/linux/tests.rs` | 283 | 11 (0) | `unsafe`, `panics` | — |
| `src/cow_memory/linux.rs` | 269 | 12 (5) | `unsafe`, `mmap-cow` | A sealed file for a paused heap and private mappings of its original bytes. |
| `src/cow_memory/pool.rs` | 175 | 9 (2) | `panics` | Bounded storage for copies of paused linear memories. |
| `src/cow_memory.rs` | 1742 | 98 (55) | `unsafe`, `mmap-cow`, `locks`, `panics` | Hardware Copy-on-Write linear memory (`CowMemoryBuffer` and `CowLinearMemory`). |
| `src/exception.rs` | 120 | 11 (11) | `unsafe`, `panics` | Underlying object referenced by a `VMExceptionRef`. |
| `src/export.rs` | 66 | 1 (1) | `globals`, `tables` | The value of an export passed from one instance to another. |
| `src/extern_ref.rs` | 46 | 4 (4) | `unsafe` | Underlying object referenced by a `VMExternRef`. |
| `src/function_env.rs` | 102 | 9 (6) | `unsafe`, `panics` | Underlying FunctionEnvironment used by a `VMFunction`. |
| `src/global.rs` | 65 | 5 (5) | `unsafe`, `globals` | A Global instance |
| `src/imports.rs` | 50 | 2 (2) | — | Resolved import pointers. |
| `src/instance/allocator.rs` | 381 | 12 (4) | `unsafe`, `panics` | This is an intermediate type that manages the raw allocation and |
| `src/instance/mod.rs` | 2125 | 128 (82) | `unsafe`, `globals`, `tables`, `panics` | An `Instance` contains all the runtime state used by execution of |
| `src/instance/ref.rs` | 135 | 8 (5) | `unsafe` | Dynamic instance allocation. |
| `src/interrupt_registry/mod.rs` | 35 | 0 (0) | — | Tracks cooperative host interrupts for running and suspended Wasm calls. |
| `src/interrupt_registry/unix.rs` | 380 | 26 (11) | `unsafe`, `locks`, `panics` | A stable poll address shared by all the instances in one store. |
| `src/interrupt_registry/unsupported.rs` | 51 | 5 (4) | — | Tracks active Wasm call entries on platforms without signal-page interrupts. |
| `src/lib.rs` | 163 | 5 (2) | `unsafe`, `mmap-cow`, `tables` | Runtime library support for Wasmer. |
| `src/libcalls/eh/dwarf/eh.rs` | 444 | 4 (1) | `unsafe`, `panics` | Parsing of GCC-style Language-Specific Data Area (LSDA) |
| `src/libcalls/eh/dwarf/mod.rs` | 69 | 4 (4) | `unsafe` | Utilities for parsing DWARF-encoded data streams. |
| `src/libcalls/eh/gcc.rs` | 326 | 5 (4) | `unsafe`, `panics` | Implementation of personality function and unwinding support for Wasmer. |
| `src/libcalls/eh/mod.rs` | 80 | 6 (6) | `unsafe`, `panics` | The implementation of Wasmer's personality function. |
| `src/libcalls.rs` | 1116 | 43 (1) | `unsafe`, `panics` | Runtime library calls. |
| `src/memory.rs` | 1060 | 85 (20) | `unsafe`, `mmap-cow`, `locks`, `panics` | Memory management for linear memories. |
| `src/mmap.rs` | 430 | 22 (17) | `unsafe`, `mmap-cow` | Low-level abstraction for allocating and managing zero-filled pages |
| `src/probestack/compiler_builtins.rs` | 359 | 1 (1) | `unsafe` | This module defines the `__rust_probestack` intrinsic which is used in the |
| `src/probestack/mod.rs` | 70 | 3 (3) | `unsafe` | This section defines the `PROBESTACK` intrinsic which is used in the |
| `src/sig_registry.rs` | 92 | 4 (4) | `locks`, `panics` | Implement a registry of function signatures, for fast indirect call |
| `src/store.rs` | 3406 | 139 (63) | `unsafe`, `globals`, `tables`, `locks`, `panics` | Discriminator identifying each arena managed inside [`StoreObjects`]. |
| `src/table.rs` | 500 | 26 (18) | `unsafe`, `tables`, `panics` | Memory management for tables. |
| `src/threadconditions.rs` | 481 | 21 (9) | `unsafe`, `locks`, `panics` | Error that can occur during wait/notify calls. |
| `src/trap/mod.rs` | 64 | 1 (1) | `unsafe` | This is the module that facilitates the usage of Traps |
| `src/trap/trap.rs` | 226 | 15 (12) | `panics` | Stores trace message with backtrace. |
| `src/trap/traphandlers.rs` | 3562 | 129 (19) | `unsafe`, `mmap-cow`, `locks`, `panics` | WebAssembly trap handling, which is built on top of the lower-level |
| `src/trap/traphandlers_baremetal.rs` | 208 | 17 (14) | `unsafe`, `locks`, `panics` | Signal-free trap handling (`baremetal` feature). |
| `src/vmcontext.rs` | 969 | 35 (18) | `unsafe`, `globals`, `tables`, `panics` | This file declares `VMContext` and several related structs which contain |
