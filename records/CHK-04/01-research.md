# CHK-04 Research: Atomic Multi-Instance Checkpointing for Dynamically Linked WASIX Applications (`dlopen` `.so` Wheels)

- **Sub-Feature ID:** `CHK-04` (Multi-instance checkpointing; also completes `LNG-17` unmodified package branching across `dlopen` `.so` wheels and resolves `EC-07`)
- **Target Crates:** `wasmer-vm` (`vendor/wasmer-engine/lib/vm`) and `wasmer-engine` (`vendor/wasmer-engine/lib/engine`), validated end-to-end with `wasix_32v1::dlopen`/`dlsym` on unmodified `python313.wasm` + real upstream WASIX `.cpython-313-wasm32-wasi.so` wheels (`markupsafe`, `numpy`)
- **Baseline Audited:** `ayushozha/unified` `main` (`1c3cdc1`, including PR #1 `CHK-02` and PR #2 `CHK-03`)

---

## 1. Exact Production Code & Binary Artifacts Inspected

1. **`vendor/wasmer-next/lib/wasix/exec/src/{dynamic.rs, abi.rs}` & `lib/wasix/v1-adapter/src/calls/dynamic.rs`:**
   - `GuestDynamicLinker` (`exec/src/dynamic.rs:30–115`) and `AbiInstance` (`exec/src/abi.rs:196–350`) expose `dl_open`, `dl_sym`, `dl_close`, and `dl_valid_handle`.
   - `wasix_32v1::dlopen`, `dlsym`, and `dl_invalid_handle` (`v1-adapter/src/calls/dynamic.rs:265–364`) are the exact host imports invoked by stock `python313.wasm` (`dylink.0` `MEM_INFO = (4,711,664 B, align 2^6, 12,804 table slots)`) whenever Python imports a compiled `.cpython-313-wasm32-wasi.so` C/Fortran/Cython extension.
2. **`vendor/wasmer-next/lib/wasix/dylink/src/{runtime/mod.rs, store.rs}`:**
   - `struct Local` (`dylink/src/runtime/mod.rs:957–976`) tracks per-`Store` multi-module state: ordered `instances: Vec<BoundModule>` (`0` = main executable, `1..=k` = `dl_open` side modules), `tls: Vec<u32>`, shared `memory: Memory`, shared `table: Table` (`"env"."__indirect_function_table"`), and relocated `GOT.mem` / `GOT.func` / `main_tls` `Global`s (`lines 979–993, 1290–1375`).
   - `StagedExports::instantiate` & `apply` (`dylink/src/store.rs:70–212`) grow the shared table (`table.grow`) and bind side-module `FuncRef`s into `[__table_base .. __table_base + table_size)`.
3. **`vendor/wasmer-engine/lib/engine/src/entities/{instance.rs, table/mod.rs}` & `lib/vm/src/{instance/mod.rs, table.rs, store.rs}`:**
   - `CHK-02` (`Instance::snapshot_mutable_globals` / `restore_mutable_globals`) snapshots and restores all mutable scalar globals (both imported `GOT.mem` / `GOT.func` / `__stack_pointer` globals and local `__tls_base` / internal non-exported globals) of **one** `Instance`.
   - `CHK-03` (`Table::snapshot_function_table` / `restore_function_table`) snapshots and restores **one** `funcref` table symbolically across `&[&Instance]`.
4. **Unmodified WASIX `.cpython-313-wasm32-wasi.so` Wheel Inspection:**
   - Audited real prebuilt WASIX C-extension `.so` binaries compiled for CPython 3.13:
     - `markupsafe/_speedups.cpython-313-wasm32-wasi.so` (`17,480` bytes, `dylink.0 = (172 B, align 2^4, 1 table slot)`, `3` local globals, `7` imports),
     - `numpy/linalg/lapack_lite.cpython-313-wasm32-wasi.so` (`316,381` bytes, `dylink.0 = (206,872 B, align 2^4, 8 table slots)`, `3` local globals, `7` `GOT.mem` imports, `25` CPython C-API imports),
     - `numpy/random/_pcg64.cpython-313-wasm32-wasi.so` (`155` imports, `62` table slots, `3` `GOT.func` imports),
     - `numpy/fft/_pocketfft_umath.cpython-313-wasm32-wasi.so` (`62` imports, `37` table slots, `5` `GOT.func` imports).

---

## 2. Why Separate Per-Instance `CHK-02` + `CHK-03` Calls Fall Short

1. **Lack of Cross-Entity All-or-Nothing Atomicity:** Calling `inst.restore_mutable_globals` in a user loop across `[main, side_1, ..., side_k]` followed by `table.restore_function_table` mutates `main` and `side_1` *before* validating `side_2..side_k` or checking `StoreObjects::table_elements` budget for the shared table. Any validation error midway leaves the `Store` in a half-rewound, corrupted state.
2. **Post-Snapshot `dlopen` Unwind Hazard:** If a checkpoint is captured with `1 + k` modules (`[main, side_1..side_k]`) and a branch subsequently calls `dlopen("extra.so")` (`side_{k+1}`), growing `__indirect_function_table`, mutating `GOT.mem`/`GOT.func`, and registering `DlHandle(k + 1)`, rewinding back to the `1 + k` checkpoint must atomically truncate `__indirect_function_table` back to its `1 + k` size/bindings, restore globals across `0..=k`, and detach/invalidate post-snapshot side-module instances `side_{k+1}..side_m`.
3. **Missing Instance-Order Shape Verification When Tables Are Sparse:** Two side modules with identical mutable-global counts (e.g., both having `3` local globals as in `_speedups.so` and `lapack_lite.so`!) but different function counts could be accidentally swapped in `&[&Instance]` if globals were restored without cross-checking per-ordinal `(num_imported_functions, total_functions)` across the entire group.

---

## 3. Alternatives Evaluated

| Option | Verdict | Reason |
| --- | --- | --- |
| **A. User-space loop over `CHK-02` + `CHK-03` without VM-level Global Pass 1** | **Rejected** | Violates all-or-nothing atomicity: a failure on `side_k` or `table` corrupts `main` and `side_1..side_{k-1}`. Also misses swapped side modules with equal global counts when no slot references one module. |
| **B. Couple multi-instance checkpointing strictly to `wasix-dylink` internal structs** | **Rejected** | Prevents embedders, C-API callers, and lightweight WASIX v1/v2 runners (`omniworld`, `wlk-checkpoint`) from snapshotting multi-module `wasmer_engine::Instance` groups directly. |
| **C. Two-pass atomic `InstanceGroupSnapshot` in `wasmer-vm` + `wasmer-engine` (`capture`, `restore`, `restore_and_unwind_extra`)** | **Selected** | Validates all `1 + k` unique `Instance` handles (both `(num_imported_functions, total_functions)` and mutable global schemas) and all unique `Table` handles (bounds, symbolic targets, and net `StoreObjects::table_elements` budget) in **Global Pass 1** before mutating a single byte in **Global Pass 2**, and provides `restore_and_unwind_extra` to atomically truncate post-snapshot `dlopen`ed `Instance` vectors on rewind. |

---

## 4. Exact `CHK-04` Design

1. **`wasmer-vm` Split-Phase Primitives (`lib/vm/src/{instance/mod.rs, table.rs, store.rs}`):**
   - Split `VMInstance::restore_mutable_globals` into `validate_mutable_globals_restore` (`&self`, Pass 1) and `apply_mutable_globals_restore_unchecked` (`&mut self`, Pass 2).
   - Add `StoreObjects::snapshot_instance_group` and `StoreObjects::restore_instance_group`:
     - Rejects empty `instances`, duplicate `Instance` handles in `instances`, and duplicate `Table` handles in `tables`.
     - **Global Pass 1:** Validates every `Instance`'s `(num_imported_functions, total_functions)` and mutable globals schema, plus every `Table`'s `funcref` mutability, min/max limits, symbolic `(slot_index, instance_ordinal, FunctionIndex)` entries, and aggregate `StoreObjects::table_elements` room.
     - **Global Pass 2:** Commits all `1 + k` instance global sets and all `T` symbolic `funcref` tables (synchronizing `VMTableDefinition`, `fixed_funcref_anyfuncs`, and `StoreObjects::table_elements.used`).
2. **`wasmer-engine` Public API (`lib/engine/src/entities/instance.rs` & `backend/sys/entities/instance.rs`):**
   - `pub struct InstanceGroupSnapshot` (re-exported at `wasmer_engine::InstanceGroupSnapshot`):
     - `InstanceGroupSnapshot::capture(store, instances: &[&Instance], tables: &[&Table]) -> Result<Self, String>`
     - `InstanceGroupSnapshot::from_parts(instance_function_counts, instance_globals, tables) -> Result<Self, String>`
     - `InstanceGroupSnapshot::restore(&self, store, instances: &[&Instance], tables: &[&Table]) -> Result<(), String>`
     - `InstanceGroupSnapshot::restore_and_unwind_extra(&self, store, loaded_instances: &mut Vec<Instance>, tables: &[&Table]) -> Result<usize, String>`
     - Inspection getters: `instance_count()`, `table_count()`, `instance_function_counts()`, `instance_globals()`, `tables()`.

---

## 5. Pre-Code Blast-Radius Plan

- **`VMOffsets` / `VMContext` binary layout:** `0` bytes changed — 100% compatible with precompiled `.wasmu` artifacts and `Cranelift`, `LLVM`, and `Singlepass`.
- **Hot-path execution overhead:** `0` instructions added to normal Wasm execution, `call_indirect`, or instantiation.
- **Unmodified WASIX `.so` Wheel Proof (`LNG-17`):** Wire real `wasix_32v1::dlopen`, `dlsym`, and `dl_invalid_handle` into `benchmarks/omniworld/engine` (`--chk04-bench`) to load, execute, branch, cross-`Store` fork, and post-snapshot `dlopen`-unwind real unmodified upstream `.cpython-313-wasm32-wasi.so` wheels (`markupsafe/_speedups.so`, `numpy/linalg/lapack_lite.so`, `numpy/random/_pcg64.so`) inside unmodified `python313.wasm`.
