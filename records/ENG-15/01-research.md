# ENG-15 & ENG-02 Gate 1 Research — Engine-Native `CowLinearMemory` & `WorldSlot` Multiplexer

## 1. Upstream Files & Functions Inspected

1. **`vendor/wasmer-engine/lib/vm/src/instance/mod.rs` (`Instance`, `VMInstance::new`, `memory_ptr`, `is_local_memory_shared`):**
   - `Instance` (`lines 55–124`) allocates per-instance `funcrefs: BoxedSlice<LocalFunctionIndex, VMCallerCheckedAnyfunc>`, `imported_funcrefs`, `functions: BoxedSlice<LocalFunctionIndex, FunctionBodyPtr>`, `function_call_trampolines`, `passive_elements`, `passive_data`, and the trailing dynamically sized `VMContext`.
   - `memory_ptr` (`lines 283–290`) and `VMInstance::new` (`lines 1296–1309`) distinguish two `VMContext` layouts for local memories:
     - **Non-shared local memory (`!is_local_memory_shared`):** `VMMemoryDefinition` (`{ base, current_length }`) is stored **inline** inside `VMContext` at `vm_definition_location`.
     - **Shared local memory (`is_local_memory_shared`) or imported memory:** `VMContext` stores a pointer `NonNull<VMMemoryDefinition>` to a host-owned `VMMemoryDefinition`.
2. **`vendor/wasmer-engine/lib/engine/src/backend/sys/entities/instance.rs` (`Instance::new`, `Instance::get_exports`):**
   - `Instance::get_exports` (`lines 64–80`) eagerly iterates over every module export (`module.exports()`), calling `VMInstance::lookup` (which inserts a `VMFunction` into `StoreObjects::functions` for every exported local function!) and builds an `Exports` (`IndexMap<String, Extern>`) wrapped in `FrozenExports`.
3. **`vendor/wasmer-engine/lib/vm/src/memory.rs` & `src/mmap.rs` (`LinearMemory`, `VMMemory`, `VMOwnedMemory`, `VMSharedMemory`, `Mmap`):**
   - `Mmap::copy` (`mmap.rs:367–380`) allocates a brand-new `mmap` and runs a synchronous `copy_from_slice` (`memcpy`) across the entire accessible byte range (`20+ MiB` for CPython 3.13 = hundreds of microseconds and `20+ MiB` of freshly dirtied physical RAM per fork!), instead of OS zero-copy Copy-on-Write (`mach_vm_remap(..., copy = TRUE)` on macOS).
4. **`vendor/wasmer-engine/lib/compiler/src/engine/resolver.rs` (`lines 164–181`) & `tunables.rs` (`BaseTunables`):**
   - `resolver.rs` enforces that a module compiled with `MemoryStyle::Static` cannot import a `MemoryStyle::Dynamic` linear memory, and asserts `export_memory_style.offset_guard_size() >= import_memory_style.offset_guard_size()`.
   - `BaseTunables` (`tunables.rs:205–293`) currently hardcodes `MemoryStyle::Static` (`8 GiB` virtual reservation per memory, capping 47-bit `arm64` processes at `16,320` memories [`EC-01`]) and exposes no builder methods for `MemoryStyle`, `wasm_stack_size`, or CoW linear memory backing.
5. **`vendor/wasmer-engine/lib/engine/src/entities/instance.rs` (`MutableGlobalsSnapshot` [`CHK-02`], `InstanceGroupSnapshot` [`CHK-04`]) & `vendor/wasmer-engine/lib/vm/src/store.rs` (`StoreObjects::reclaim_unused` [`ENG-16`]):**
   - `InstanceGroupSnapshot` atomically captures and restores per-instance mutable globals + symbolic `(instance_ordinal, FunctionIndex)` shared `funcref` tables across `[main, side_1, ..., side_k]`, including `restore_and_unwind_extra` for post-snapshot `dlopen` unwind, while `Store::reclaim()` (`ENG-16`) recycles dropped `VMInstance` arena slots in `StoreObjects`.
6. **`benchmarks/omniworld/engine/src/py_vm.rs` (`CowMemBuffer`, `MachCowSharedMemory`, `DynamicCowTunables`, `ThreadWorldPool`) & `src/main.rs` (`run_stage2`):**
   - Contains ~330 lines of benchmark-local `mach_vm_*` FFI (`CowMemBuffer`, `MachCowSharedMemory`), a `thread_local! NEXT_HOST_COW_MEM` injection workaround for `Memory::new`, and ad-hoc single-instance world multiplexing in `main.rs`.

---

## 2. Quantitative Root-Cause Analysis of `EC-04` (`~3.1–4.1 MB` per Eager `Instance`)

On unmodified `python313.wasm` (`18.09 MB` WASIX binary: `31,593` functions, `19,551` exports, `12,816`-slot `__indirect_function_table`), calling `wasmer_engine::Instance::new` per world allocates four large duplicate structures that contain **zero per-world mutable guest data**:

| Per-`Instance` Structure | Calculation (`python313.wasm`) | Heap / Physical Footprint | Mutable by Guest Wasm? |
| --- | --- | ---: | --- |
| `VMInstance::funcrefs` | `~31,400` local fns × `32 B` (`VMCallerCheckedAnyfunc`) | `~1,005 KB` (`~1.01 MB`) | **No** (immutable `{ func_ptr, sig_hash, vmctx, trampoline }`) |
| `VMInstance::functions` + trampolines + `VMContext` | `~31,400 × 8 B` + `SignatureIndex` trampolines + imports | `~290 KB` (`~0.29 MB`) | **No** (only scalar `VMGlobalDefinition`s & table defs mutate) |
| `StoreObjects::functions` (`get_exports`) | `19,500+` exported fns × `~88 B` (`ArenaSlot<VMFunction>`) | `~1,716 KB` (`~1.68 MB`) | **No** |
| `Instance::exports` (`FrozenExports` `IndexMap`) | `19,551` `(String, Extern)` entries + hash buckets | `~1,100 KB` (`~1.07 MB`) | **No** |
| Per-world `VMTable` (`12,816` slots) | `12,816 × 16 B` (`TableElement`) | `~205 KB` (`~0.20 MB`) | Only on `dlopen` / dynamic `table.set` (captured symbolically by `CHK-03`/`CHK-04`) |
| **Total Eager `Instance` Overhead (`EC-04`)** | **Duplicated for every eager world** | **`~3.1 – 4.1 MB / world`** (`~4.8 ms / world`) | **`>99.9%` immutable boilerplate!** |

At `1,024` eager worlds, per-instance boilerplate alone consumes **`>3.2 GB`** of physical RAM; at `16,384` eager worlds it requires **`>50 GB`** (OOMing developer workstations and saturating server RAM before a single trajectory runs). Meanwhile, the actual per-world mutable state consists solely of:
1. **Copy-on-Write linear memory mapping (`CowMemoryBuffer`)** — `0` physical pages copied at fork time via `mach_vm_remap(..., copy = TRUE)` (`~1.5–1.8 KB` kernel `vm_map_entry` + `64 B` struct).
2. **Multi-instance mutable globals & symbolic function-table delta (`Arc<InstanceGroupSnapshot>`)** — shared `O(1)` via `Arc` across unmutated forks and updated atomically (`~42–103 µs`) on checkpoint!
3. **Embedder context `C`** (e.g., CoW in-memory VFS overlay, open FD offsets, virtual clock, deterministic RNG seed, and `dlopen` handle records).

Note also a key improvement uncovered during research for multi-instance dynamic-linking workloads (`CHK-04` -> `ENG-15`): in `CHK-04`, cloning a `MultiInstanceWorldSnapshot` deep-cloned `InstanceGroupSnapshot` (`18,905` `FunctionTableEntry` items = `~227 KB` per world) even before stepping. Holding `group: Arc<InstanceGroupSnapshot>` inside `WorldSlot<C>` makes `WorldSlot::fork_cow_with` `O(1)` on `group` until `checkpoint_slot` commits a new post-step `InstanceGroupSnapshot`, cutting **8-instance `CPython + NumPy + scikit-learn` standby memory from `230.89 KB/world` down to `<2 KB/world`**!

---

## 3. Alternatives Considered

| Option | Description | Verdict |
| --- | --- | --- |
| **A. Keep CoW & multiplexing inside `benchmarks/omniworld`** | Leave `MachCowSharedMemory` and slot switching in `py_vm.rs` / `main.rs`. | **Rejected:** Leaves `wasmer-engine` users stuck with `~3.1+ MB` per eager `Instance` (`EC-04`), duplicates raw `mach_vm_*` FFI, and relies on `thread_local!` hacks to inject CoW memories into `Store`. |
| **B. Share `funcrefs` inside `VMInstance` while still creating `N` `VMInstance`s** | `VMCallerCheckedAnyfunc` embeds `vmctx: *mut VMContext` (different per `VMInstance`!), so `funcrefs` cannot be shared byte-for-byte across distinct `VMInstance` pointers without changing Cranelift/LLVM/Singlepass `call_indirect` ABI, and `FrozenExports` + `VMTable` would still cost `~1.3+ MB`/instance. | **Rejected:** High compiler-ABI blast radius (`Cranelift` + `LLVM` + `Singlepass` + C-API) and still `~1,000x` heavier than `WorldSlot`. |
| **C. Engine-Native `CowMemoryBuffer` + `CowLinearMemory` (`wasmer-vm`) & `WorldSlot<C>` + `WorldExecutor` (`wasmer-engine`) (Chosen)** | Promote cross-platform CoW linear memory (`mach_vm_remap` on macOS, `mmap`+`mprotect` on Linux/Unix, `Mmap` fallback on non-Unix) into `wasmer-vm`, add opt-in `BaseTunables` builders (`with_memory_style`, `with_wasm_stack_size`, `with_cow_memory`), expose `Memory::{new_cow, from_cow, as_cow}` + `WorldSlot<C>` + `WorldExecutor` (`InstanceGroupMultiplexer`) in `wasmer-engine`, and refactor `py_vm.rs` to consume them directly. | **Chosen:** Zero compiler/ABI changes, `<2 KB/world` standby footprint (`>1,500x` denser than eager `Instance`), automatic `CHK-04` multi-instance `dlopen` unwind + on-demand side-module loading + `ENG-16` `Store::reclaim()` integration, and 100% cross-platform compilation. |

---

## 4. Exact Design Chosen

### 4.1 `wasmer-vm`: `CowMemoryBuffer` & `CowLinearMemory` (`vendor/wasmer-engine/lib/vm/src/cow_memory.rs`)
- **`CowMemoryBuffer` (`Send + Sync`):**
  - Reserves `[0 .. reservation_bytes + offset_guard_size)` page-aligned virtual memory with `[0 .. used_bytes)` mapped `READ | WRITE` and `[used_bytes .. total_bytes)` hardware-protected `PROT_NONE` (`VM_PROT_NONE`).
  - **macOS (`#[cfg(target_os = "macos")]`):** Uses `mach_vm_allocate`, zero-copy `mach_vm_remap(..., VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE, ..., copy = TRUE)` (`0` physical bytes copied at fork/rewind time!), `vm_protect`, and `mach_vm_deallocate` on `Drop`. Handles `used_pages == 0` without zero-length `mach_vm_remap` calls, and on `overwrite_cow_from` when `self.used_pages > snapshot.used_pages`, atomically replaces `[snapshot_bytes .. prev_used_bytes)` via `mach_vm_allocate(VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE)` + `vm_protect(VM_PROT_NONE)` so post-snapshot `memory.grow` dirty pages are returned to the kernel and guaranteed zero-filled on future growth!
  - **Linux & other Unix (`#[cfg(all(unix, not(target_os = "macos")))]`):** Uses `libc::mmap(MAP_PRIVATE | MAP_ANON, PROT_NONE)` + `libc::mprotect(PROT_READ | PROT_WRITE)`, `MAP_FIXED` tail reset on shrink-rewind, and `libc::munmap` on `Drop`.
  - **Non-Unix (`#[cfg(not(unix))]`):** Uses `Mmap::accessible_reserved` fallback.
- **`CowLinearMemory` (`Clone + Send + Sync`, implements `LinearMemory`):**
  - Supports host/imported memories (`CowLinearMemory::new`, `CowLinearMemory::new_with_style`) AND module-defined local memories (`CowLinearMemory::from_definition`).
  - **Zero-UAF Local-Memory Binding:** `CowMemoryInner` always owns a heap-stable `Box<UnsafeCell<VMMemoryDefinition>>` (`host_vm_def`). When bound to a non-shared local `VMInstance` memory slot via `from_definition`, `VMCowLocalMemory` registers `bound_vmctx_def: Some(vm_definition_location)` and clears it to `None` in `Drop::drop` (which runs before `VMInstance::drop` in both `StoreObjects` field drop order and `ENG-16` `reclaim_unreachable_instance_components`), making UAF impossible even if a cloned `CowLinearMemory` outlives its `Store`!
  - Implements `ThreadConditions` (`do_wait` / `do_notify`) for shared WASIX `+atomics` modules and `LinearMemory::as_cow(&self) -> Option<CowLinearMemory>`.

### 4.2 `wasmer-compiler`: Opt-In `BaseTunables` Builders (`tunables.rs`)
- Preserves `BaseTunables::new()` defaults (`MemoryStyle::Static`, `wasm_stack_size: None`, standard `VMMemory`) 100% unchanged, while adding:
  - `with_memory_style(MemoryStyle)` / `set_memory_style(Option<MemoryStyle>)`
  - `with_wasm_stack_size(usize)` / `set_wasm_stack_size(Option<usize>)`
  - `with_cow_memory(Pages)` / `set_cow_memory(Option<Pages>)`

### 4.3 `wasmer-engine`: `Memory::{new_cow, from_cow, as_cow}`, `WorldSlot<C>`, & `WorldExecutor` (`InstanceGroupMultiplexer`)
- **`Memory::new_cow(&mut store, ty, reservation_pages) -> Result<(Memory, CowLinearMemory), MemoryError>`:** Automatically queries `store.engine().tunables().memory_style(&ty)` so the created `CowLinearMemory` matches the `Engine`'s compiled `MemoryStyle` (`Static` or `Dynamic`) without `thread_local!` hooks or custom `Tunables` boilerplate.
- **`WorldSlot<C = ()>` (`src/entities/world_slot.rs`):**
  - Holds `(memory: Arc<CowMemoryBuffer>, group: Arc<InstanceGroupSnapshot>, modules: Option<Arc<[Module]>>, context: C)`.
  - `fork_cow(&self)` / `fork_cow_with(&self, context)` materializes an independent OS CoW VM mapping via `CowMemoryBuffer::fork_cow()` while sharing the immutable `Arc<InstanceGroupSnapshot>` and `Option<Arc<[Module]>>` in `O(1)`.
- **`WorldExecutor` (`pub type InstanceGroupMultiplexer = WorldExecutor;`):**
  - Holds 1 warm execution unit (`Store` + `Memory` + `CowLinearMemory` + `main_instance: Instance` + `side_instances: Vec<Instance>` + `tables: Vec<Table>`).
  - `Instance::is_from_store(&self, store)` added across backends for clean `Store` ownership verification.
  - `checkpoint_slot(context) -> Result<WorldSlot<C>, String>`: captures `CowLinearMemory::snapshot_cow()` + `InstanceGroupSnapshot::capture` + module identities `[main_module, side_1_module, ...]`.
  - `mount_slot(&slot) -> Result<usize, String>`: validates memory reservation, exact `Module` prefix identity (when present), and `InstanceGroupSnapshot` Pass-1 schema **before** mutating any state; atomically restores `0..=k` globals + tables, unwinds any extra post-snapshot `dlopen`ed side modules (`k+1..m`), rewinds `CowLinearMemory`, and invokes `self.store.reclaim()` (`ENG-16`) when `unwound > 0`!
  - `mount_slot_with_loader(&slot, loader_fn) -> Result<(usize, usize), String>`: handles bidirectional dynamic-linking switches (`1 -> 3 -> 1 -> 8` modules or `[main, libA.so] <-> [main, libB.so]`) by unwinding divergent trailing side modules, invoking `loader_fn` only for missing side modules, and restoring the full `1 + k` checkpoint!
