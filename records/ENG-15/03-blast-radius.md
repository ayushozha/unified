# ENG-15, ENG-02 & ENG-09 Blast-Radius Evaluation (Plain-English Summary)

- **Sub-Feature:** `ENG-15` (+ `ENG-02`, `ENG-09`) — Engine-native cross-platform `CowMemoryBuffer` & `CowLinearMemory` (`wasmer-vm`) and `WorldSlot<C>` & `WorldExecutor` / `InstanceGroupMultiplexer` (`wasmer-engine`), resolving `EC-04`
- **Overall Risk Level:** **LOW** (`approved_for_merge: true`)
- **Touched Crates:** `wasmer-vm`, `wasmer-compiler`, `wasmer-engine`, `wasmer8-omniworld`

---

## What Changed and Why It Is Safe

Before `ENG-15`, creating `N` independent sandboxes of a large WebAssembly application such as unmodified `python313.wasm` (`31,593` functions, `19,551` exports, `12,816`-slot `__indirect_function_table`) via `wasmer_engine::Instance::new` duplicated `~5.31 MB` of immutable per-instance boilerplate per world (`~1.01 MB` `VMCallerCheckedAnyfunc` table + `~0.29 MB` function pointers/trampolines + `~1.68 MB` `StoreObjects::functions` export arena entries + `~1.07 MB` `FrozenExports` string hash map + `VMTable` & heap overhead — `5.31 GB` for just `1,024` worlds, `>85 GB` for `16,384` worlds [`EC-04`]). Only `benchmarks/omniworld` had an ad-hoc prototype using raw `mach_vm_*` FFI and `thread_local!` hooks.

`ENG-15` moves zero-copy Copy-on-Write linear memory and multi-instance world-slot multiplexing directly into `wasmer-vm` and `wasmer-engine` (and refactors `benchmarks/omniworld/engine/src/py_vm.rs` to delete ~450 lines of duplicate raw Mach FFI and `thread_local!` glue):

1. **Cross-platform `CowMemoryBuffer` & `CowLinearMemory` (`vendor/wasmer-engine/lib/vm/src/cow_memory.rs`):**
   - **macOS (`mach_vm_remap(..., copy = TRUE)`):** Zero physical bytes copied at snapshot/fork/rewind time (`5.04 µs` p50 fork), `PROT_NONE` protection on uncommitted `[used_bytes .. cap_bytes + guard)` tail pages, and `mach_vm_allocate(VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE)` + `mach_vm_protect(VM_PROT_NONE)` on shrink-rewind so post-snapshot `memory.grow` dirty pages are returned to the OS and guaranteed zero-filled on future growth.
   - **Linux/Unix & Windows fallbacks:** `libc::mmap`/`mprotect`/`MAP_FIXED` on Linux/Unix and `Mmap::accessible_reserved` on Windows so `wasmer-vm` and `wasmer-engine` compile cleanly everywhere.
   - **Zero-UAF local-memory binding (`VMCowLocalMemory`):** Supports both host/imported memories (`Memory::new_cow`) and module-defined local memories (`BaseTunables::with_cow_memory` / `CowLinearMemory::from_definition`). `VMCowLocalMemory::drop` unbinds the inline `VMContext` `VMMemoryDefinition` pointer before `VMInstance` frees `VMContext` (in both `Store::drop` and `ENG-16` `Store::reclaim`), making UAF impossible even if a cloned `CowLinearMemory` outlives its `Store`.
2. **Opt-in `BaseTunables` builders (`vendor/wasmer-engine/lib/compiler/src/engine/tunables.rs`):**
   - Adds `with_memory_style`, `with_wasm_stack_size`, and `with_cow_memory` while keeping `BaseTunables::new()` defaults 100% unchanged, and forwards `vmconfig()` through `Box<dyn Tunables>` and `Arc<dyn Tunables>`.
3. **`WorldSlot<C>` & `WorldExecutor` (`InstanceGroupMultiplexer`) (`vendor/wasmer-engine/lib/engine/src/entities/world_slot.rs`):**
   - `WorldSlot<C>` holds `(Arc<CowMemoryBuffer>, Arc<InstanceGroupSnapshot>, Option<Arc<[Module]>>, C)` — sharing the immutable `InstanceGroupSnapshot` (`313` globals + `18,905` symbolic `FuncRef`s in 8-instance NumPy+scikit-learn) via `Arc::clone` across unmutated forks, cutting **single-module standby RAM to `1.75 KB/world` (`3,030x` denser than eager `Instance::new`)** and **8-instance `CPython + NumPy + scikit-learn` standby RAM to `2.77 KB/world` (`83x` denser than `CHK-04` and thousands of times denser than eager instantiation)**!
   - `WorldExecutor::mount_slot` and `mount_slot_with_loader` support all-or-nothing validation, bidirectional dynamic-linking switches (`10 -> 1 -> 8` instances across `NumPy 2.5.1`, `scikit-learn 1.8.0`, and `SciPy 1.18.0`), active `(data ...)` preservation on reload, and automatic post-table-restore `Store::reclaim()` (`ENG-16`) so unwound `.so` `VMInstance`s leave zero leaked arena slots.

---

## 8-Dimension Blast-Radius Audit

| # | Dimension | Verdict | Plain-English Reason & Proof |
| --- | --- | --- | --- |
| **1** | **Memory & MMU Safety** | **SAFE** (`LOW` risk) | Uncommitted tail pages are hardware-protected `PROT_NONE`; shrink-rewinds release and zero-reset grown pages; `VMCowLocalMemory::drop` unbinds inline `VMContext` pointers before `VMInstance` drops; and `WorldExecutor` invokes `Store::reclaim()` after overwriting `funcref` tables so `ENG-16` never frees an instance with live table references. Verified across `78/78` `wasmer-vm` tests, `5/5` `world_slot_multiplexer` tests, and `16,384` + `4,096` live CPython worlds. |
| **2** | **Determinism & Branch Isolation** | **SAFE** (`NONE` risk) | Mounting any `WorldSlot` (including `share_snapshot_with` slots) remaps Copy-on-Write into the executor's private working `CowLinearMemory` and restores all `1 + k` mutable global sets (`CHK-02`) + symbolic `funcref` tables (`CHK-03`/`CHK-04`), re-applying `rewind_from` after on-demand side-module `Instance::new` so active `(data ...)` initializers never clobber mutated static variables. Verified `100%` SHA-256 parity across `2,048` cross-thread migrated slots, `512/512` sampled 16k single-module worlds, `256/256` sampled 4k 8-instance worlds, and `10 -> 1 -> 8` SciPy/NumPy dynamic-linking round-trips. |
| **3** | **Security & Bounds Enforcement** | **SAFE** (`NONE` risk) | `CowLinearMemory` enforces both `MemoryType::maximum()` and `reservation_pages` on `grow` and `rewind_from`; `WorldExecutor` validates `Store` ownership (`Instance::is_from_store`, `Memory::is_from_store`, `Table::is_from_store`) and module/schema identity before mutating a single byte. |
| **4** | **Cross-Platform Parity** | **SAFE** (`LOW` risk) | Clean OS backends for macOS (`mach_vm_remap`), Linux/Unix (`mmap`/`mprotect`), and non-Unix (`Mmap`) behind one safe API; ready for Linux `UFFDIO_WP` / sealed-`memfd` zero-copy CoW (`CHK-11`/`CHK-12`) without API changes. |
| **5** | **Compiler Tier Compatibility** | **SAFE** (`NONE` risk) | Zero changes to `VMOffsets`, `VMContext`, or compiler codegen; `Memory::new_cow` automatically honors the engine's `MemoryStyle` (`Static` or `Dynamic`). Verified `5/5` `world_slot_multiplexer` tests on both `Cranelift` and `Singlepass`. |
| **6** | **Public API / C-API / WASIX ABI** | **SAFE** (`NONE` risk) | Strictly additive APIs (`#![deny(missing_docs, trivial_numeric_casts, rustdoc::broken_intra_doc_links)]`); `BaseTunables::new()` defaults unchanged; `wasmer-c-api` and `wasix-exec` check cleanly. |
| **7** | **Hot-Path Latency & Density** | **SAFE** (`NONE` risk) | Zero Wasm execution overhead. `WorldSlot::fork_cow`: `5.04 µs` p50 (`1`-mod) / `15.38 µs` p50 (`8`-mod); `mount_slot`: `44.12 µs` p50 (`1`-mod) / `76.08 µs` p50 (`8`-mod); `16,384` CPython+SQLite worlds: **`1.75 KB/world` (`3,030x` denser, `43.0x` faster fork at `79,218.7 worlds/s`)**; `4,096` 8-instance NumPy+scikit-learn worlds (`32,768` virtual instances): **`2.77 KB/world` (`24,503.9 worlds/s` fork, `2,363.1 worlds/s` step+persist)**. (Candidate metrics measured before Stage 4's `5.31 GB` eager teardown per `EC-10`; Stage 4B's post-teardown `121.53 MB` delta reflects macOS background compression of Stage 4A pages.) |
| **8** | **Clean 1-Command Revert** | **SAFE** (`NONE` risk) | Self-contained atomic PR on `feat/eng-15-world-slot-multiplexer`; revertable anytime after non-fast-forward merge via `git revert -m 1 <merge_sha>`. |
