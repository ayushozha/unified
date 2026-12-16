# Gate 1 Research — `ENG-16` & `ENG-14`: `StoreObjects` Generational Freelist, Safe Slot Reclamation, and Configurable Dynamic Table Budgets

## 1. Upstream Files & Functions Inspected

1. **`vendor/wasmer-engine/lib/vm/src/store.rs`**
   - `StoreObject` (`lines 14-47`), `TableElementBudget` (`lines 52-64`), `StoreObjects` (`lines 68-854`), `StoreHandle<T>` (`lines 861-960`), and `InternalStoreHandle<T>` (`lines 967-1033`).
2. **`vendor/wasmer-engine/lib/vm/src/vmcontext.rs` & `vendor/wasmer-engine/lib/types/src/vmoffsets.rs`**
   - `VMFunctionImport`, `VMTableImport`, `VMMemoryImport`, and `VMGlobalImport` (`vmcontext.rs:66-281`), plus `VMOffsets::vmmemory_import_handle` (`vmoffsets.rs:585`). Verified that `InternalStoreHandle<T>` is `#[repr(transparent)]` around `NonZeroUsize` (`8` bytes on 64-bit, `4` bytes on 32-bit) and its exact size and offset are asserted against `VMOffsets`, while generated machine code reads `.definition` / `.body` / `.environment` directly and only Rust libcalls look up `.handle`.
3. **`vendor/wasmer-engine/lib/vm/src/instance/mod.rs`**
   - `Instance` layout (`lines 55-110`), `VMInstance::new` (`lines 1148-1292`), `VMInstance::lookup_by_declaration` (`lines 1362-1415`), and `build_funcrefs` (`lines 1910-1951`).
4. **`vendor/wasmer-engine/lib/vm/src/exception.rs`, `extern_ref.rs`, `libcalls.rs`, and `interrupt_registry/`**
   - `wasmer_vm_alloc_exception` (`libcalls.rs:701-710`), `VMExceptionObj` / `VMExceptionRef` (`exception.rs:18-99`), `VMSharedTagIndex` (`instance/mod.rs:1165`), `VMExternRef` (`extern_ref.rs:30-45`), and `InterruptState::entries` (`interrupt_registry/unix.rs:64-103`).
5. **`vendor/wasmer-engine/lib/compiler/src/constants.rs`, `engine/tunables.rs`, `engine/artifact.rs`, and `engine/resolver.rs`**
   - `DEFAULT_MAX_TABLE_ELEMENTS` (`constants.rs:46`), `Tunables::max_table_elements` & `Tunables::create_tables` (`tunables.rs:18-20, 122-157`), `BaseTunables` (`tunables.rs:206-267`), and `Artifact::instantiate` (`artifact.rs:885-933`).
6. **`vendor/wasmer-engine/lib/engine/src/entities/store/` & `backend/sys/entities/`**
   - `Store` (`entities/store/mod.rs`), `StoreObjects::from_store_ref` (`entities/store/obj.rs:46-62`), `Module::instantiate` (`sys/entities/module.rs:166-247`), `Instance::get_exports` (`sys/entities/instance.rs:64-80`), `Table::new` (`sys/entities/table.rs:106-134`), `Function::new_*` (`sys/entities/function/mod.rs:79-410`), and existing compiler/wast tests (`tests/compilers/issues.rs:1855`, `tests/wast/wasmer/table_grow_imported_max_elements.wast`, `tests/wast/wasmer/table_huge.wast`, `async_runtime.rs:849`, `tests/function_env.rs:56`).

---

## 2. Exact Root Causes of `EC-02` and `EC-03`

### 2.1 `EC-02`: Hardcoded `1,000,000` Store-Wide `max_table_elements` Ceiling
1. **Conflation of per-module fixed inline table limits with store-wide aggregate budgets:**
   - `DEFAULT_MAX_TABLE_ELEMENTS = 1_000_000` (`wasmer-compiler/src/constants.rs:46`) was authored to bound a *single module's* inline `VMContext` fixed `VMCallerCheckedAnyfunc` cache (`validate_module_fixed_table_size` in `compiler.rs:960`, ~32 MiB).
   - `Tunables::max_table_elements()` (`tunables.rs:18`) reused that same `1_000_000` constant as the aggregate ceiling across **all** tables of **all** instances inside a `Store` (`entities/store/obj.rs:54`).
   - Because unmodified `python313.wasm` declares a `12,816`-slot `__indirect_function_table` (and `19,050` slots once `NumPy` + `scikit-learn` + `SciPy` `.so` wheels load), `78 * 12,816 = 999,648` fits, and **instance `#79` fails** with `Table elements (12816) exceed the room left in the store (352)`.
2. **No ergonomic configuration path on `BaseTunables` or `Store`:**
   - `BaseTunables` (`tunables.rs:206`) is an empty `pub struct BaseTunables {}` with no builder or setter for `max_table_elements`, forcing embedders to implement the entire `unsafe trait Tunables` boilerplate just to change one integer.
   - `wasmer::Store` exposes no public `set_max_table_elements`, `max_table_elements`, `table_elements_used`, or `table_elements_room` methods, and `Tunables::create_tables` (`tunables.rs:129`) re-checks `self.max_table_elements()` instead of `context.max_table_elements()`, which would ignore runtime `Store` budget raises.

### 2.2 `EC-03`: Append-Only `Vec` Retention & Permanent Table-Budget Leak in `StoreObjects`
1. Every arena in `StoreObjects` (`memories`, `tables`, `globals`, `functions`, `instances`, `extern_objs`, `exceptions`, `tags`, `function_environments`) is an append-only `Vec<T>` indexed by 1-based `InternalStoreHandle<T>` (`NonZeroUsize`).
2. Dropping a `wasmer::Instance` (and its `Exports`) drops nothing in `StoreObjects`:
   - Each `python313.wasm` instantiation appends `1` `VMInstance` (`~3.1 MB` of `VMCallerCheckedAnyfunc` + `VMContext`), `1` `VMMemory`, `1` `VMTable` (`+12,816` permanently charged to `table_elements.used`), `225` `VMGlobal`s, `15+` exported `VMFunction`s (allocated lazily in `lookup_by_declaration` without deduplication), and `VMTag`s.
   - Even if a long-lived `Store` runs **one** transient sandbox at a time (create -> run -> drop), `table_elements.used` never decreases (crashing at iteration `#79` for CPython!) and RAM grows linearly without bound across `50,000+` transient cycles.

---

## 3. Memory-Safety Traps & Alternatives Considered

Before choosing the reclamation design, we audited every raw pointer and ABI assumption in `wasmer-vm`:

1. **Why packing generation bits into the upper 32 bits of `InternalStoreHandle::idx` fails:**
   - `VMSharedTagIndex::new(m.index() as u32)` (`instance/mod.rs:1165`) and `wasmer_vm_alloc_exception` (`exnref.index() as u32` in `libcalls.rs:709`) cast `InternalStoreHandle::index()` to `u32` and reconstruct the handle via `InternalStoreHandle::from_index(val as usize)`. Packing generation bits into bits `32..63` of `InternalStoreHandle` would truncate on `as u32` and break Wasm exception handling.
   - Keeping `InternalStoreHandle<T>` as a pure 1-based slot index (`NonZeroUsize`, recycled via per-arena freelists so slot indices remain small `< u32::MAX`) while storing `generation: u32` on `ArenaSlot<T>` and `StoreHandle<T>` preserves `100%` `VMOffsets` layout and `u32` `exnref`/tag compatibility while catching stale external `StoreHandle<T>` accesses deterministically.
2. **Why freeing `VMInstance` when `wasmer::Instance` drops (while exports or importers survive) causes Use-After-Free (`UAF`):**
   - Local `VMMemory`, `VMTable` (including `fixed_funcref_anyfuncs`), and `VMGlobal` hold `MaybeInstanceOwned::Instance(NonNull<...>)` pointers directly into the defining `VMInstance`'s `VMContext`, and exported Wasm `VMFunction`s point directly into `VMInstance::funcrefs`.
   - Conversely, freeing a local `VMMemory` when `instance.exports` is cleared while `instance` itself is still running would break `instance.memories[0]` during `memory.grow`.
   - **Solution (Co-Owned Instance Unit):** A `VMInstance` and all of its local children (`local memories`, `local tables`, `local globals`, `local tags`, and `exported local VMFunctions`) form a single atomic lifetime unit `U(inst)`. Any external `StoreHandle` or importing `VMInstance` referencing *any* member of `U(inst)` keeps the entire `U(inst)` alive (`inst.internal_pins > 0`). Only when `inst` itself AND every member of `U(inst)` have zero external leases and zero external importers does `U(inst)` reclaim atomically as a unit. Because Wasm imports must exist before an importing instance is created (outside host state), cross-instance import edges form a strict time-ordered DAG without cycles.
3. **Why cross-instance `VMFuncRef` pointers inside shared `VMTable`s / `VMGlobal`s must be guarded:**
   - In dynamic linking (`dlopen` / shared `funcref` tables), side module `inst_side` writes `VMFuncRef` (`NonNull<VMCallerCheckedAnyfunc>`) pointers into `main_table`. If `inst_side` is dropped while `main_table` still holds a raw pointer into `inst_side.funcrefs`, `call_indirect` on `main_table` would UAF. Similarly, a standalone host `Function::new_typed` placed into a `Table` via `Table::set` and then dropped on the host leaves a raw pointer to `VMFunction.anyfunc` inside `Table`.
   - **Solution (`funcrefs_may_escape` + fast range check):** Standalone sandboxes whose `FuncRef`s never entered an imported table, host `Value::FuncRef`, or externally read/imported table reclaim in strict `O(1)` with zero table scans. Whenever an instance or host `VMFunction` *may* have written `FuncRef`s into a live table or `FuncRef` global, freeing is deferred if any remaining live `funcref` `VMTable` or `FuncRef` `VMGlobal` still holds a pointer in `[funcrefs_base, funcrefs_end)`. Once that table truncates/overwrites those slots (e.g., `CHK-03` `restore_function_table` / `CHK-04` `restore_and_unwind_extra` / `Table::set(None)`) or drops, the deferred owner is cleanly reclaimed.
4. **Why first-class unboxed Wasm references (`VMExternObj` / `VMExceptionObj`) differ from structural entities:**
   - `externref` and `exnref` pass raw integer slot indices (`RawValue`) onto the Wasm stack, tables, and globals without holding a Rust `StoreHandle`. Any `VMExternObj` or `VMExceptionObj` whose raw index is handed to Wasm (`escaped_to_wasm = true`) is only swept when idle (`!has_active_entries()`) and unreferenced by any external `StoreHandle` and any live `ExternRef` table/global.
5. **Why reclamation must never run while a Wasm stack frame or suspended async activation is entered on the `Store`:**
   - If a re-entrant host callback drops handles and calls `Instance::new` while guest frames are active on the CPU stack or suspended on an async fiber stack, freeing a `VMInstance` mid-call could invalidate an active `vmctx` register on return.
   - **Solution (`!has_active_entries()` guard):** `StoreObjects` checks `interrupt_registry` active entry count (`InterruptState::entries >= ENTRY` on Unix, plus an atomic entry counter on non-Unix/baremetal). While any synchronous or suspended async Wasm entry is active, dead-slot events stay queued in `StoreHandleTracker` and drain automatically on the next idle top-level `Store` operation or explicit `Store::reclaim()`.

---

## 4. Chosen Architecture (`ENG-16` + `ENG-14`)

1. **Dynamic Table Budgets (`wasmer-compiler`, `wasmer-vm`, `wasmer-engine`):**
   - Introduce `DEFAULT_STORE_MAX_TABLE_ELEMENTS: u32 = 8_388_608` (`8 Mi` elements = `64 MiB` max `RawTableElement` vector per default `Store`, supporting **`654` concurrent `12,816`-slot `python313.wasm` instances** out-of-the-box on `Store::default()` while keeping `DEFAULT_MAX_TABLE_ELEMENTS = 1_000_000` for compile-time single-module fixed inline tables and rejecting `10,000,000`-slot table bombs).
   - Add `BaseTunables::with_max_table_elements(self, max: u32) -> Self`, `BaseTunables::set_max_table_elements(&mut self, max: u32) -> &mut Self`, and `BaseTunables::max_table_elements(&self) -> u32`, and make `Tunables::create_tables` enforce `context.max_table_elements()`.
   - Expose `Store::set_max_table_elements(&mut self, max: u32)`, `Store::max_table_elements(&self) -> u32`, `Store::table_elements_used(&self) -> u32`, and `Store::table_elements_room(&self) -> u32`.
2. **Generational `StoreArena<T>` + `Arc<SlotLease>` External Reference Tracking (`wasmer-vm`):**
   - Replace append-only `Vec<T>` storage in `StoreObjects` with `StoreArena<T>` holding generational `ArenaSlot<T>` entries (`generation: u32`, `SlotState::Occupied(T) | Free { next_free }`, `Weak<SlotLease>`, `ext_leased`, `internal_pins`, `owner_instance`) and an intrusive `free_head: Option<u32>` freelist.
   - `StoreHandle<T>` carries `(id: StoreId, internal: InternalStoreHandle<T>, generation: u32, lease: Option<Arc<SlotLease>>)`. Cloning a `StoreHandle<T>` is a lock-free `Arc::clone`. Only when the **last** external clone drops does `SlotLease::drop` push `(kind, slot_idx, generation)` to `StoreHandleTracker` and set `has_pending = true`.
   - Update `StoreHandle::retain_internal(ctx, internal)` across `Extern::from_vm_extern` (`Function`, `Memory`, `Table`, `Global`, `Tag`), `ExternRef`, and `Exception` so exported handles participate identically in external lease tracking, and cache `exported_functions` per `LocalFunctionIndex` on `VMInstance` so repeated `lookup()` calls reuse the same `VMFunction` slot.
   - When an idle `Store` allocates a new handle (or when `Store::reclaim(&mut self) -> usize` is called explicitly), `StoreObjects::reclaim_pending_if_idle()` drains `pending`, frees unreachable standalone objects and co-owned `VMInstance` units, credits reclaimed `VMTable::size()` back to `table_elements.used`, increments slot generations, and pushes freed indices onto per-type freelists.
   - Expose `Store::reclaim(&mut self) -> usize` and `Store::object_stats(&self) -> StoreObjectStats` for deterministic reclamation and live vs. capacity telemetry.

---

## 5. Pre-Code 8-Dimension Blast-Radius Plan

1. **Memory/MMU & Leak Safety:** Verify `50,000–100,000` transient sandbox cycles inside one `Store` keep `StoreObjectStats::live_*`, `capacity_*`, `table_elements_used`, `ri_phys_footprint`, and `RSS` flat (`O(1)` steady state) with zero UAF when exported `Memory`/`Table`/`Global`/`Function` handles outlive `Instance`.
2. **Determinism & Branch Isolation:** Verify `CHK-02`, `CHK-03`, and `CHK-04` snapshot/restore tests pass unchanged and that unwinding + dropping a `dlopen`ed side module reclaims its slots once its `FuncRef`s are truncated out of `__indirect_function_table`.
3. **Security & Escape Surface:** Verify explicit tight `max_table_elements` budgets (`BaseTunables::with_max_table_elements` and `Store::set_max_table_elements`) still deterministically block excess `Table::new`, `table.grow`, and `Instance::new`, and stale generations cannot cause ABA aliasing.
4. **Cross-Platform Parity:** Pure Rust `Arc`/`Weak`/`parking_lot::Mutex` + platform-independent `StoreArena<T>`; active-entry tracking works on both Unix (`interrupt_registry::unix`) and non-Unix (`interrupt_registry::unsupported`).
5. **Compiler Tier Compatibility:** `InternalStoreHandle<T>` remains `#[repr(transparent)] NonZeroUsize`, so `VMOffsets` is unchanged across `Cranelift`, `LLVM`, and `Singlepass`.
6. **Public API / C-API / WASIX ABI Stability:** All new `BaseTunables`, `Store`, and `StoreObjects` methods are additive; `StoreArena<T>` preserves `len()`, indexing, and `IntoIterator` so `wasmer-c-api`, `wasix-exec`, and existing `StoreObject::list_mut` tests compile cleanly.
7. **Hot-Path Tail-Latency Impact:** `InternalStoreHandle::get` remains direct `Vec` indexing + 1 enum tag check; `reclaim_pending_if_idle` is a single `Acquire` boolean load when no handles dropped.
8. **Clean Revertability:** Isolated on `feat/eng-16-store-freelist-and-table-cap` for 1-command `git revert -m 1 <merge_sha>`.
