# Domain 02 — Checkpointing & Hardware Copy-on-Write (`CHK-01..26`)

## 1. Read First
- `vendor/wasmer-engine/lib/vm/src/global.rs` & `instance/mod.rs` (local vs imported mutable `VMGlobal` storage)
- `vendor/wasmer-engine/lib/vm/src/table.rs` (`VMTable`, `RawTableElement`)
- `vendor/wasmer-engine/lib/vm/src/cow_memory.rs` (`CowMemoryBuffer`, `CowLinearMemory`, zero-fault sparse hydration & `fork_cow_resized`)
- `vendor/wasmer-engine/lib/engine/src/entities/world_slot.rs` & `world_checkpoint.rs` (`WorldSlot<C>`, `WorldExecutor`, `WorldCheckpointArchive` `.wchk`, `IncrementalWorldDelta` `.wdlt`)
- `vendor/wasmer-engine/lib/engine/src/entities/cow_vfs.rs` (`CowOverlayVfs`, `VfsBaseLayer`, `VfsResourceQuota`, two-level POSIX FD/OFD restoration, `WorldStateDiff` / `WorldSlot::diff_inspect`)
- `vendor/wasmer-engine/lib/engine/src/entities/artifact_cache_and_dag.rs` (`CheckpointDagStore` 2-level Merkle `4 KiB` `BLAKE3` `.wpak`/`.wnod` store, `PortableWorkerBundle` `.wbnd`, `RestoreSanitizePolicy`, `TenantEncryptionKey`)
- `vendor/wasmer-next/lib/wasix/exec/src/base.rs`, `memory_image.rs`, `pagemap.rs`, `fork.rs`, `asyncify.rs`, `dynamic.rs`
- `benchmarks/omniworld/engine/src/py_vm.rs` (`PySlotContext` binary kernel state codec + `PyWorldExecutor`)

## 2. Core Invariants & Data Layout
- A complete unmodified WASIX process checkpoint (`CHK-01..06`) consists of **five coupled pieces**:
  1. Linear memory image (`mach_vm_remap(..., copy=TRUE)` on macOS; `Base` `memfd` `MAP_PRIVATE` + `UFFDIO_WP`/`pagemap` dirty pages on Linux),
  2. **All mutable Wasm globals** (both imported globals like `__stack_pointer` **and** non-exported internal local globals like `mimalloc` `#24`/`#215` across main + `dl_open` side-module `Instance`s!),
  3. Indirect function table state (`__indirect_function_table` size & `FuncRef` bindings when dynamic `.so` libraries load),
  4. Kernel VFS overlay (`OverlayFs` / `KernelState.overlay`) + open FD table (`path`, `offset`, `flags`), and
  5. Virtual monotonic clock, PRNG state, and virtual socket buffers (`wlk-vnet-switch`).

## 3. Blast-Radius Checklist for Checkpointing Edits
- Verify cross-instance fork (`Instance A -> Snapshot -> fresh Instance B`) AND in-place `rewind()` (`Instance A -> Snapshot -> Mutate -> Rewind Instance A`).
- Verify zero memory leakage across `1,000+` consecutive snapshot/rewind cycles (`mach_vm_deallocate` / `munmap` on drop).
- Verify 100% SHA-256 parity on uncommitted SQLite transactions, paused Python `yield` generators, and `dlopen` C extensions (`NumPy`, `pandas`, `scikit-learn`).
