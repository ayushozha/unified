# CHK-03 Research: Memory-Safe Symbolic Function Table Snapshots for Dynamic Linking, Rewind & Cross-Store Fork

- **Sub-Feature ID:** `CHK-03` (Function table snapshots; prerequisite for `CHK-04` multi-instance `dlopen` checkpointing and `EC-07`)
- **Target Crates:** `wasmer-vm` (`vendor/wasmer-engine/lib/vm`) and `wasmer-engine` (`vendor/wasmer-engine/lib/engine`)
- **Upstream Baseline Audited:** `wasmer-engine 17118add9a` + PR #1 (`CHK-02`)

---

## 1. Exact Production Code Inspected

1. **`vendor/wasmer-engine/lib/vm/src/table.rs`:**
   - `TableElement` & `RawTableElement` (lines `20–43`): `8`-byte union holding either `Option<VMExternRef>` or `Option<VMFuncRef>`.
   - `struct VMTable` (lines `79–90`): owns `vec: Vec<RawTableElement>`, `maximum: Option<u32>`, `table: TableType`, `style: TableStyle`, `vm_table_definition: MaybeInstanceOwned<VMTableDefinition>`, and `fixed_funcref_anyfuncs: Option<NonNull<VMCallerCheckedAnyfunc>>`.
   - `VMTable::set_fixed_funcref_anyfuncs` (lines `182–193`) and `set_with_construction` (lines `284–316`): when `table.is_fixed_funcref_table()` (`minimum == maximum`), `Cranelift`, `LLVM`, and `Singlepass` read `VMCallerCheckedAnyfunc` entries directly from an inline cache inside `VMContext` (`vmctx_fixed_funcref_table_anyfuncs`) rather than dereferencing `VMTableDefinition.base`. Any table restoration path MUST update `fixed_funcref_anyfuncs` alongside `self.vec` whenever `fixed_funcref_anyfuncs` is `Some`.
   - `VMTable::grow` (lines `224–261`): resizes `self.vec` and updates `VMTableDefinition { current_elements, base }`. There is currently **no shrink/truncate path** when rewinding a table that grew after a snapshot.
   - `VMTable::copy_on_write` (lines `374–379`): broken for two reasons—it allocates only `table.minimum()` slots (failing with `TableAccessOutOfBounds` if the table ever grew) and copies raw `VMFuncRef` pointers across tables.
2. **`vendor/wasmer-engine/lib/vm/src/instance/mod.rs` & `vmcontext.rs` & `lib.rs`:**
   - `VMFuncRef(pub NonNull<VMCallerCheckedAnyfunc>)` (`lib.rs:123`) and `VMCallerCheckedAnyfunc` (`vmcontext.rs:625–640`): embeds `func_ptr`, `type_signature_hash`, `vmctx: VMFunctionContext`, and `call_trampoline`.
   - `Instance::funcrefs: BoxedSlice<LocalFunctionIndex, VMCallerCheckedAnyfunc>` and `Instance::imported_funcrefs: BoxedSlice<FunctionIndex, NonNull<VMCallerCheckedAnyfunc>>` (`instance/mod.rs:99–103`), populated eagerly in `build_funcrefs` (`instance/mod.rs:1858–1899`) and resolved via `Instance::func_ref(FunctionIndex)` (`instance/mod.rs:620–630`).
   - Crucially, every local Wasm function's `VMFuncRef` points directly into **that specific `Instance`'s `self.funcrefs` contiguous slice**, and its `VMCallerCheckedAnyfunc.vmctx` holds **that specific `Instance`'s `vmctx_ptr`**. Every imported function's `VMFuncRef` points either into the exporting Wasm `Instance`'s `funcrefs` slice (`lookup_by_declaration`, lines `1372–1375`) or into a `Store`-owned `VMFunction`'s `MaybeInstanceOwned::Host` allocation (`resolver.rs:103–133`).
3. **`vendor/wasmer-engine/lib/vm/src/store.rs`:**
   - `TableElementBudget` (`lines 52–64`) and `StoreObjects::reserve_table_elements` / `grow_table` (`lines 211–240`): charges `table_elements.used` against `Tunables::max_table_elements` (`1,000,000` default, `EC-02`). Truncating a grown table during in-place rewind must credit `old_size - target_size` back to `table_elements.used` so repeated `dlopen` + `rewind` cycles never leak store table budget.
   - `StoreObjects` stores `tables: Vec<VMTable>`, `instances: Vec<VMInstance>`, and `table_elements: TableElementBudget` in disjoint struct fields (`lines 68–76`), enabling safe split-borrow restoration without temporary `Vec` allocations or aliasing `unsafe` casts.
4. **`vendor/wasmer-engine/lib/engine/src/entities/table/` & `backend/sys/entities/table.rs` & `entities/instance.rs`:**
   - `wasmer_engine::Table` wraps `BackendTable::Sys(sys::Table)` (`handle: StoreHandle<VMTable>`), while `wasmer_engine::Instance` wraps `BackendInstance::Sys(sys::Instance)` (`_handle: StoreHandle<VMInstance>`).
   - Note from `lib/engine/Cargo.toml`: `wasmer-types` is unconditionally available across all backends (`sys`, `v8`, `js`), whereas `wasmer-vm` is optional under `sys`. Public snapshot structs in `wasmer-engine` must therefore depend only on `std` and `wasmer-types`.
5. **`vendor/wasmer-next/lib/wasix/exec/src/dynamic.rs`, `table_analysis.rs`, and `lib/wasix/dylink/src/{runtime/mod.rs, store.rs}`:**
   - In WASIX dynamic linking (`GuestDynamicLinker::dl_open` -> `wasix-dylink`), the main module and all `.so` side modules (`numpy`, `scipy`, `scikit-learn`, `pandas`) share one `"env"."__indirect_function_table"`.
   - When a side module is loaded, `StagedExports::instantiate` (`dylink/src/store.rs:97–100`) and `StoreImage::main_prepare` (`dylink/src/runtime/mod.rs:1630–1641`) call `table.grow(store, end - size, Value::FuncRef(None))` to expand `__indirect_function_table`, after which active element segments (relocated by `env.__table_base`) and `StagedExports::apply` (`dylink/src/store.rs:204–210`) write side-module `Value::FuncRef(Some(function))` handles into the newly grown slots (as well as lazy/closure slots in `dylink/src/runtime/closures.rs:805–809`).

---

## 2. Why Existing Table Copy Mechanisms Are Insufficient and Memory-Unsafe

1. **Dangling Pointers & Cross-Branch `VMContext` Corruption:** Blindly copying raw `VMFuncRef` (`NonNull<VMCallerCheckedAnyfunc>`) pointers from `Instance A` / `Store A` into `Instance B` / `Store B` leaves `Table B`'s entries pointing at `Instance A`'s `vmctx_ptr` and `funcrefs` heap buffer. Invoking `call_indirect` or WASIX `call_dynamic` (`EC-11`) in the forked world silently mutates `Instance A`'s linear memory and globals—or triggers an immediate use-after-free segfault once `Store A` is dropped.
2. **Dynamic `dlopen` Table Growth (`EC-07`):** Stock `python313.wasm` starts with a `12,816`-slot `__indirect_function_table`, and loading `.so` C extensions grows that table dynamically. Forking onto a freshly instantiated `[main, side_1, ...]` group requires growing the target table from `12,816` to the snapshot's exact grown size, whereas rewinding an existing world after speculative `dlopen` / `table.grow` calls requires truncating the table back to the snapshot's exact `table_size` and resetting all post-snapshot or cleared slots to `FuncRef(None)`.

---

## 3. Alternatives Evaluated

| Option | Verdict | Reason |
| --- | --- | --- |
| **A. Fix `VMTable::copy_on_write` to grow and `memcpy` `RawTableElement`s** | **Rejected** | Fundamentally memory-unsafe across `Instance`s and `Store`s: copied `VMFuncRef` pointers retain the source `Instance`'s `vmctx_ptr` and dangle as soon as the source `Store` is dropped. |
| **B. Build a `HashMap<usize, (u32, FunctionIndex)>` over every function of every `Instance` on each snapshot** | **Rejected** | `python313.wasm` has `~26,000` functions (`18.09 MB`). Inserting `26,000+` pointers into a `HashMap` on every snapshot adds hundreds of microseconds and megabytes of transient heap churn. |
| **C. Contiguous `funcrefs` range lookup + lazy imported-function map -> portable `FunctionTableSnapshot` (`SymbolicFuncRef`)** | **Selected** | Each `Instance`'s local `funcrefs` is a single contiguous `BoxedSlice<LocalFunctionIndex, VMCallerCheckedAnyfunc>`. Checking `ptr in [base, end)` resolves local Wasm functions in `O(1)..O(log M)` pointer arithmetic (`0` heap allocations for `26,000` local functions!), while a tiny lazy map over `imported_funcrefs` (`~80` imports) resolves host/imported `FuncRef`s and rejects unowned external `FuncRef`s cleanly with `Err(String)`. |

---

## 4. Exact `CHK-03` Design

1. **Portable Public Types in `wasmer-engine` (`entities/table/mod.rs`, re-exported at crate root):**
   - `SymbolicFuncRef { pub instance_ordinal: u32, pub function_index: FunctionIndex }` (`FunctionIndex` re-exported from `wasmer_types`).
   - `FunctionTableEntry { pub slot_index: u32, pub target: SymbolicFuncRef }`.
   - `FunctionTableSnapshot`: stores `table_size: u32`, `instance_function_counts: Box<[(u32, u32)]>` (`(num_imported_functions, total_functions)` per ordinal in `&[&Instance]`), and sparse sorted non-null `entries: Box<[FunctionTableEntry]>`, plus validated `from_parts(...)` constructor and read-only inspection getters.
   - `Table::snapshot_function_table(&self, store: &impl AsStoreRef, instances: &[&Instance]) -> Result<FunctionTableSnapshot, String>`.
   - `Table::restore_function_table(&self, store: &mut impl AsStoreMut, instances: &[&Instance], snapshot: &FunctionTableSnapshot) -> Result<(), String>`.
2. **Two-Pass Atomic VM Execution (`wasmer-vm/src/{store.rs, table.rs, instance/mod.rs}`):**
   - **Snapshot:** Verifies `Store` ownership of `Table` and all `Instance`s, checks `table.ty().ty() == Type::FuncRef`, resolves every non-null slot in `0..table.size()` to `(instance_ordinal, FunctionIndex)` via contiguous `local_funcrefs` pointer-range lookup (preferring the lowest defining `instance_ordinal`) with fallback to `imported_funcrefs`, and returns `Err(String)` if any slot holds an `ExternRef` or an unowned external host `FuncRef`.
   - **Restore Pass 1 (All-or-Nothing Validation):** Validates `Store` ownership, `Type::FuncRef`, `!table.style().is_readonly()`, `instances.len() == snapshot.instance_count()`, exact `(num_imported_functions, total_functions)` match at every ordinal, `table.minimum() <= snapshot.table_size() <= table.maximum()`, `StoreObjects::table_elements` budget availability if growing, and bounds of every `(slot_index, instance_ordinal, function_index)` before mutating any state.
   - **Restore Pass 2 (Zero-Allocation Split-Borrow Write):** Resizes or truncates `VMTable::vec` to `snapshot.table_size()`, adjusts `StoreObjects::table_elements.used` (charging growth or crediting truncation), updates `VMTableDefinition { current_elements, base }`, clears `0..table_size` to `FuncRef(None)`, and writes each resolved target `VMFuncRef` from `target_instances[instance_ordinal].checked_func_ref(function_index)` into `VMTable::vec` (and `fixed_funcref_anyfuncs` when present).

---

## 5. Pre-Code Blast-Radius Hypothesis

- **`VMOffsets` / `VMContext` binary layout:** `0` bytes changed — 100% binary-compatible with existing `.wasmu` precompiled Mach-O/ELF caches and all compiler backends (`Cranelift`, `LLVM`, `Singlepass`).
- **Hot-path execution overhead:** `0` instructions added to `call_indirect`, `table.get`, `table.set`, or `Instance::new`.
- **Memory & Store-budget safety:** Eliminates dangling `VMFuncRef` pointers across `Store`s/threads and prevents `StoreObjects::table_elements` budget leaks across repeated `table.grow` + `rewind` cycles.
