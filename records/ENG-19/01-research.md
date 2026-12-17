# ENG-19 research: zero-copy host-guest buffers

Written before any code, on base `56c0e45f09` (local register, 148/276 validated).

## What the capability asks for

`SPECIFICATION.md` ENG-19: "Pass large arrays/tensors across host-guest boundary without serialization." Register gap: "Build pinned host-guest shared-memory view API." Status before this work: Not Implemented, no code.

## What already exists (checked on this base)

- `vendor/wasmer-engine/lib/vm/src/cow_memory.rs`
  - `os_cow::RawRegion` (macOS) already wraps `mach_vm_allocate`, `mach_vm_remap` and `mach_vm_protect`. `fork_cow_compact`, `overwrite_cow_from` and `remap_prefix_from` all use `mach_vm_remap(copy = TRUE, VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE)` to place copy-on-write pages at a fixed address. So the kernel primitive this feature needs is already used and trusted in the repo.
  - `CowLinearMemory` keeps one fixed reservation per memory (`MemoryStyle::Dynamic { offset_guard_size: 0 }` plus a reservation), so the base address never moves on `memory.grow`. Every state change goes through `CowMemoryInner::state` (a `Mutex<CowMemoryState>`). `snapshot_cow`, `rewind_from`, `rewind_dirty_from` (through `rewind_using`) and `LinearMemory::copy` are the only ways to snapshot, fork or rewind a working memory.
  - `CowMemoryBuffer::drop` scrubs committed bytes when `zero_on_drop` (SEC-23) is on. That matters: a scrub over a shared host mapping would zero the host's data.
- `vendor/wasmer-engine/lib/engine/src/entities/memory/mod.rs::Memory::as_cow` returns the `CowLinearMemory` behind a public `wasmer::Memory`. `WorldExecutor`/`WorldSlot` (`entities/world_slot.rs`) call `snapshot_cow` and `rewind_from` and turn errors into `String`s.
- PAR-05 / PAR-05a (`benchmarks/omniworld/engine/src/py_vm/exchange.rs::call_bytes`) and LNG-21 move bytes by copying them into a checked command buffer inside guest memory. They copy every byte; that is the "before" for this feature.
- SDK-01 (`lib/sdk/rl-python`) exposes immutable checkpoints to host Python with the buffer protocol. That is host-side zero-copy reading of guest memory, the opposite direction.
- Codex branches read only, not edited: `feat/rt-08-shared-event-ring` (`lib/sdk/world/src/ring.rs`) is a one-page shared Wasm memory queue of 16-byte messages between Stores. `feat/rt-07-event-ingestion`, `feat/rt-09-parity-frames` and `feat/rt-11-duplex-stream` build event queues and streams on top. None of them moves large arrays or maps host pages. No overlap with this design: ENG-19 touches only `cow_memory.rs` plus a new submodule.

Gap: there is no way to make a large host array visible inside a guest's linear memory without copying every byte.

## How others solve it (what each one copies)

- **Arrow C Data Interface / C Stream** (arrow.apache.org/docs/format/CDataInterface.html): a producer hands a consumer `ArrowArray` structs that hold raw buffer pointers plus a `release` callback. It is zero-copy only because both sides share one address space. Buffers are recommended to be 64-byte aligned. We keep two ideas: one descriptor per buffer, and an explicit release step.
- **DLPack** (`dlpack.h`, the `__dlpack__` / `from_dlpack` protocol): a `DLTensor` is `data` pointer, `byte_offset`, shape, strides and device, with a deleter. Again zero-copy needs a shared address space. The CPU case (`kDLCPU`) is a pointer and a byte length, so a mapped byte range plus a shape descriptor covers it.
- **Pyodide** (`PyProxy.getBuffer`, `JsProxy.to_py`, `to_memoryview`): wasm32 linear memory cannot alias a JS `ArrayBuffer`, so every JS-to-Python array transfer is a copy into the Wasm heap. Only Python-to-JS can be a view (`getBuffer` returns a typed array over Wasm memory).
- **wasmtime** (`Memory::data_mut`, `MemoryCreator`, `LinearMemory`): the documented way to pass a large input is a guest allocator export plus a host `memcpy` into guest memory. A custom `MemoryCreator` could back the whole linear memory with host memory, but there is no API to map a host buffer into a sub-range of an existing guest memory.
- **WebAssembly multi-memory**: lets a module declare a second memory that the host could supply. C, Rust and CPython compiled for wasm32 cannot address a second memory from normal pointers, so unmodified guests (our main target) cannot use it.
- **Component model resources / `borrow<T>`**: handles with lifetimes, but list and buffer arguments are still copied by the canonical ABI.
- **Arrow Flight / Arrow IPC** and **pickle protocol 5 out-of-band buffers**: serialization-free framing, but crossing a process boundary through a pipe or socket copies the bytes through the kernel. Arrow IPC over shared memory can be zero-copy for the reader, but the producer must write the data into the shared segment first unless it was born there.

## What "zero copy" can honestly mean for a wasm32 guest

A wasm32 guest can only read its own linear memory, one contiguous range starting at offset 0. It can never dereference a host address. So true zero-copy means the **same physical pages** must appear at some offset inside the guest's linear memory.

Delivered definition (page remap):
- The guest reserves a landing range inside its own linear memory with its own allocator (so its allocator still owns that range).
- The host asks the kernel to map the host buffer's physical pages over that range (`mach_vm_remap` with `VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE`). No byte is read or written by the CPU for the page-aligned interior.
- Pages are 16 KiB on macOS arm64. Only pages that lie fully inside the granted host range are mapped, so no neighbouring host byte can ever become visible. A host range that does not start or end on a page boundary has at most two partial pages (under 16 KiB each); those few bytes are copied, and the API reports exactly how many.
- The landing address keeps the host address's offset within a page, so a 64-byte aligned Arrow buffer stays 64-byte aligned in the guest, and SIMD loads stay aligned.

Two access modes:
1. **Read-only snapshot** (`copy = TRUE`): the guest sees the bytes as they were at grant time. Kernel copy-on-write keeps the host buffer and the guest view independent: a guest write lands in a private guest page and never reaches the host; a later host write copies only the touched host page. Snapshot, fork and rewind of the world work normally because the pages are ordinary private guest memory from then on.
2. **Shared read-write** (`copy = FALSE`): host and guest share the physical pages, so a guest can write a result the host reads with no copy out. Requires a page-aligned start and length. While such a view is live, `snapshot_cow`, `rewind_from`, `rewind_dirty_from` and `LinearMemory::copy` return a typed `MemoryError::UnsupportedOperation`, because a copy-on-write snapshot would silently break the sharing. Releasing the view maps fresh zero pages over the range, so the guest can no longer reach host data.

Not delivered (stated plainly):
- No mapping of host memory outside the guest's linear memory (impossible for wasm32).
- No multi-memory path, no GPU (`kDLCUDA`) tensors, no Arrow C Stream iterator.
- Linux is not implemented in this sub-feature; the API returns a typed `Unsupported` error there. Linux needs a `memfd`-backed host buffer and `mmap(MAP_FIXED)`, because anonymous Linux pages cannot be remapped into another range the way Mach allows (see mem-005).
- Memories that are not `CowLinearMemory` (plain `VMOwnedMemory`) are not supported: their base can move on grow.
- Python host bindings and a WASIX CPython/NumPy guest consumer are follow-ups (ENG-19b, ENG-19c). This sub-feature is the engine primitive plus a measured Wasm SIMD guest.

## Rejected alternative: strict write protection for read-only views

Mapping read-only views with `VM_PROT_READ` would make a guest store trap, which looks stricter. But WASIX host functions (for example `fd_read`) write into guest memory from host code. A guest could pass the protected range as a read buffer and make host code fault, which crashes the whole host process. Copy-on-write gives the same host guarantee (the host buffer can never change) without that crash path. The guest-visible effect: guest writes to a read-only view succeed but only change the guest's private copy.

## Design chosen

New file `vendor/wasmer-engine/lib/vm/src/cow_memory/host_view.rs`, plus small hooks in `cow_memory.rs`:
- `HostViewAccess { ReadOnlySnapshot, SharedReadWrite }`, `HostViewGrant` (guest offset, length, mapped bytes, copied bytes, access, id), `HostViewError` (typed: out of bounds, misaligned landing, unaligned shared buffer, unsupported platform, kernel error, unknown grant).
- `unsafe CowLinearMemory::map_host_view(guest_offset, host_ptr, len, access) -> Result<HostViewGrant, HostViewError>`; `CowLinearMemory::release_host_view(grant)`; `CowLinearMemory::live_shared_host_views()`; helper `host_view_landing_offset(region_start, host_ptr)`.
- Hooks: `snapshot_cow` and `rewind_using` refuse while shared views are live; `impl Drop for CowMemoryState` unmaps live shared views before the buffer drops, so a SEC-23 scrub can never zero host data.

## Expected blast radius

- Code touched: one new module, about 20 lines of hooks in `cow_memory.rs`, one re-export in `lib.rs`. No signature changes; no `VMOffsets`, compiler or WASIX ABI change.
- Hot path: the only new cost on existing paths is reading a `usize` counter under a lock that is already held in `snapshot_cow` and `rewind_using`.
- Security: the host must pass a valid buffer (the function is `unsafe`). The guest gains nothing new: it still only addresses its own linear memory; the bounds check happens on the host side before mapping; partial pages are copied, never mapped.
- Tests to run: existing `cow_memory` unit tests and `lib/engine/tests/world_slot_multiplexer.rs`, plus new tests for parity, bounds, release, read-only isolation, snapshot/fork/rewind and alignment.
