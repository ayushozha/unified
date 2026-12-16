# Domain 01 — Core Execution Engine (`ENG-01..22`)

## 1. Read First
- `vendor/wasmer-engine/lib/vm/src/store.rs` (`StoreObjects`, `TableElementBudget`)
- `vendor/wasmer-engine/lib/vm/src/instance/mod.rs` & `allocator.rs` (`VMInstance`, `InstanceAllocator`, `VMOffsets`)
- `vendor/wasmer-engine/lib/vm/src/memory.rs` (`LinearMemory`, `VMMemory`, `MemoryStyle`)
- `vendor/wasmer-engine/lib/compiler/src/engine/artifact.rs` (PR `#196` `17118add9a` Mach-O file-backed deserialization)
- `vendor/wasmer-engine/lib/engine/src/entities/instance.rs`, `store/mod.rs`, & `artifact_cache_and_dag.rs` (`ContentAddressedArtifactCache`)
- `vendor/wasmer-next/lib/cli/src/` (compiler default selection)

## 2. Core Invariants & Data Layout
- `VMInstance` ends with a dynamically sized `VMContext` buffer computed by `VMOffsets`. Changing `VMOffsets` changes machine-code offsets emitted by `Cranelift`, `LLVM`, and `Singlepass` simultaneously!
- `StoreObjects` holds 1-based `InternalStoreHandle<T>` indices into generational `StoreArena<T>` freelists (`ENG-16`: `u32` slot generations + atomic `SlotLease` external handle tracking + fixed-point connected-component reclamation + `DEFAULT_STORE_MAX_TABLE_ELEMENTS = 8,388,608`), a heap-stable `Box<VMStoreFuel>` wired to `VMOffsets::vmctx_fuel_slot()` (`ENG-17`: zero-AST-mutation Cranelift basic-block fuel metering at `+1.58%` ML / `+2.33%` Forge-1M overhead), and retains `keep_alive: Vec<Arc<dyn Any + Send + Sync>>` for compiled code pages.
- Bounded RL/agent modules (`<= 64 MiB`) must use `BaseTunables::new().with_memory_style(MemoryStyle::Dynamic { offset_guard_size: 0 })` (`ENG-01`) rather than `8 GiB` `Static` cages, large (`10,000+`-function) multi-world workloads must multiplex `wasmer_engine::WorldSlot<C>` (`CowMemoryBuffer` + `Arc<InstanceGroupSnapshot>`) across warm `wasmer_engine::WorldExecutor`s (`ENG-15` / `ENG-02`: `1.75 KB/world` single-module = `3,030x` denser than `5.31 MB` eager `Instance::new`; `2.77 KB/world` 8-instance dynamic `.so` group), and cold worker startup should hydrate pre-initialized `.wchk` `WorldCheckpointArchive` runtime images (`ENG-08`: `33.98 ms` fresh `Store` = `15.16x` faster, `48.27 ms` self-contained fresh OS process = `10.67x` faster on 8-instance `CPython 3.13 + NumPy 2.5.1 + scikit-learn 1.8.0 + SQLite 3.53.3`).

## 3. Blast-Radius Checklist for Engine Edits
- Touching `VMOffsets` or `VMContext`: MUST test `Cranelift`, `Singlepass`, and `c-api`.
- Touching `StoreObjects`: MUST verify `keep_alive` drop ordering (code must outlive `instances`, `tables`, and `functions`).
- Touching Mach-O / ELF artifact loading: MUST verify warm `deserialize_from_file` latency stays `<10 ms` on `python313.wasm`.
