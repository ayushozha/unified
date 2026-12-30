# Crate Index: `wasix-exec` (`vendor/wasmer-next/lib/wasix/exec`)

- **Source tree:** `wasmer-next` · **Files:** `35` · **Lines:** `36555` · **Functions:** `1703` (`397` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/abi.rs` | 952 | 92 (25) | `dlopen`, `asyncify`, `panics` | Guest ABIs: which imports an instance gets, and how the engine enters it, ends it and |
| `src/abort.rs` | 40 | 5 (3) | — | Host aborts: a [`RuntimeError`] that ends a guest invocation for host control flow. |
| `src/asyncify.rs` | 2418 | 106 (38) | `mmap-cow`, `asyncify`, `locks`, `panics` | The asyncify build configuration: binaryen's `--asyncify` lets the host unwind the guest's |
| `src/base.rs` | 410 | 16 (6) | `unsafe`, `mmap-cow`, `panics` | The frozen image under a linear memory, which fork children share copy-on-write. |
| `src/cancellation.rs` | 1046 | 49 (21) | `locks`, `panics` | Abandoning the outer waiter cancels its guest on the original owning worker. |
| `src/cancellation_tests.rs` | 1683 | 84 (0) | `unsafe`, `locks`, `panics` | Match instantiation's native-scope subprocess proofs, using a real LoaderControl. |
| `src/cleanup.rs` | 417 | 40 (12) | `locks`, `panics` | One local retirement owner spans preparation, every exec image and final drain. |
| `src/contexts.rs` | 926 | 38 (14) | `asyncify`, `locks`, `panics` | Explicit context switches retain each context's call on the owning runner. Every context is |
| `src/cooperative.rs` | 276 | 7 (2) | `unsafe` | Host-only loader work while the exact pending guest/syscall future stays pinned. |
| `src/cputime.rs` | 1463 | 72 (20) | `locks`, `panics` | CPU accounting by the mode observed at a periodic tick, as Linux's |
| `src/descriptor.rs` | 140 | 3 (1) | — | The ABI descriptor: the custom section (`wasixv2.abi`) in which a module declares which |
| `src/dynamic.rs` | 371 | 26 (2) | `dlopen`, `locks`, `panics` | Store-local authority borrowed by the four generated dynamic-loader shims. |
| `src/embedding.rs` | 707 | 26 (20) | `asyncify`, `locks`, `panics` | Store-local execution handles for externally owned embedding processes. |
| `src/exports.rs` | 304 | 13 (5) | `panics` | The guest exports the host calls into or reads, as the `guest` interface of the canonical WIT |
| `src/fork.rs` | 302 | 12 (5) | `asyncify`, `panics` | The wasixv2 imports of the asyncify build configuration, on top of [`crate::asyncify`]: |
| `src/function.rs` | 613 | 33 (11) | `panics` | Function operations on the calling store, through ordinary syscall dispatch. |
| `src/generated.rs` | 9345 | 334 (1) | `mmap-cow`, `dlopen`, `asyncify` | — |
| `src/instantiation.rs` | 2433 | 118 (23) | `unsafe`, `asyncify`, `locks`, `panics` | Ordered, store-local custom bindings, independent of the selected process ABI. |
| `src/kill.rs` | 495 | 26 (11) | `panics` | Force kill: how a task the kernel killed leaves guest code that makes no syscalls. |
| `src/lib.rs` | 2157 | 76 (36) | `asyncify`, `locks`, `panics` | The engine side: loading images, mapping tasks to instances, suspending the guest while a call is |
| `src/loader.rs` | 132 | 8 (1) | — | Turning executables and side modules into compiled modules. An embedder plugs in a |
| `src/memory/browser.rs` | 135 | 11 (6) | `panics` | C1 synchronous foreign copies. Linux authority: mm/memory.c:__access_remote_vm |
| `src/memory.rs` | 2583 | 156 (29) | `unsafe`, `mmap-cow`, `asyncify`, `locks`, `panics` | Guest memory as the host reaches it, and the low guard. |
| `src/memory_image.rs` | 721 | 24 (6) | `unsafe`, `panics` | The copy of linear memory a fork child starts from. |
| `src/pagemap.rs` | 243 | 16 (4) | `unsafe`, `mmap-cow`, `panics` | Which host pages of a mapping hold anything, from Linux's `/proc/self/pagemap` |
| `src/plain.rs` | 154 | 15 (0) | — | Commands whose guest imports are entirely provided by the embedder. |
| `src/preparation.rs` | 883 | 51 (20) | `asyncify`, `locks`, `panics` | Host-only preparation of imports before the main instance exists. |
| `src/process.rs` | 2252 | 123 (40) | `mmap-cow`, `asyncify`, `locks`, `panics` | Process images: `execve` replaces the instance with a new one of the image the kernel |
| `src/signal.rs` | 227 | 11 (3) | `asyncify`, `panics` | Signal delivery on the return-to-guest path: the frame the guest's trampoline receives and |
| `src/spawn_custody.rs` | 650 | 32 (10) | `asyncify`, `locks`, `panics` | A host-only spawn owns its child until reap or an explicit successor transfer. |
| `src/syscall_import.rs` | 124 | 4 (2) | — | Syscall imports end inside their own call, as a Linux syscall does. |
| `src/table_analysis.rs` | 424 | 14 (5) | `locks`, `panics` | Host-derived table stability. Never read a guest assertion or retain its module bytes. |
| `src/thread.rs` | 900 | 18 (7) | `asyncify`, `locks`, `panics` | Guest threads. A thread created with a shared address space is another instance of the |
| `src/unwind.rs` | 295 | 12 (4) | `panics` | Custody of an engine error while ordinary syscall layers finish an import. |
| `src/wasixv2.rs` | 334 | 32 (4) | `asyncify` | The native `wasixv2` guest ABI: the generated import table, `_start`, the thread entry, the |
