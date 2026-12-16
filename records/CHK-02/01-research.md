# CHK-02 Research: Snapshot & Restore Internal Non-Exported Mutable Wasm Globals

- **Sub-Feature ID:** `CHK-02` (also unlocks `LNG-17` for single-module WASIX packages)
- **Target Crates:** `wasmer-vm` (`vendor/wasmer-engine/lib/vm`) and `wasmer-engine` (`vendor/wasmer-engine/lib/engine`)
- **Upstream Baseline Audited:** `wasmer-engine 17118add9a`

---

## 1. Exact Production Code Inspected

1. **`vendor/wasmer-engine/lib/vm/src/instance/mod.rs`:**
   - `struct Instance` (lines `55–110`): holds `module: Arc<ModuleInfo>`, `globals: BoxedSlice<LocalGlobalIndex, InternalStoreHandle<VMGlobal>>`, `funcrefs: BoxedSlice<LocalFunctionIndex, VMCallerCheckedAnyfunc>`, and trailing `vmctx: VMContext`.
   - `Instance::imported_global(&self, index: GlobalIndex) -> &VMGlobalImport` (lines `185–188`): resolves imported globals via `vmctx_imported_globals_begin()`.
   - `Instance::global_ptr(&self, index: LocalGlobalIndex) -> NonNull<VMGlobalDefinition>` (lines `349–352`): resolves locally defined globals inline inside `VMContext` via `vmctx_globals_begin()`.
   - `initialize_globals(instance: &Instance)` (lines `1715–1747`): shows how `RawValue` (`val.u128()`) is initialized—crucially, line `1737` (`GlobalInit::RefFunc(func_idx)`) writes `instance.func_ref(*func_idx).unwrap().into_raw()`, which points directly into **that specific instance's** `self.funcrefs` slice!
2. **`vendor/wasmer-engine/lib/vm/src/store.rs`:**
   - `StoreObjects::as_u128_globals(&self)` (lines `264–268`) and `set_global_unchecked(&self, idx, val)` (lines `273–278`): iterates `self.globals` across **all instances in the entire `Store`** without filtering by `Instance`, mutability, or `FuncRef`/`ExternRef` pointer safety.
3. **`vendor/wasmer-engine/lib/engine/src/entities/instance.rs` & `backend/sys/entities/instance.rs`:**
   - `wasmer_engine::Instance` wraps `BackendInstance::Sys(sys::Instance)` which holds `_handle: StoreHandle<VMInstance>`. Currently, `Instance` only exposes `exports: FrozenExports`, hiding all non-exported internal globals.

---

## 2. Why Existing Behavior Fails on Unmodified WASIX Binaries

Stock upstream `python313.wasm` (`18,086,812` bytes, SHA-256 `3fc48792e8f667333a6397fd9ce6961a5a76cd69160c5af6af074a32c0baf3f4`, embedded directly inside Wasmer's `.webc` container `a9fa8202...`) defines internal non-exported mutable `i32` globals (`GlobalIndex(24)` and `GlobalIndex(215)`) used by `mimalloc` for `_mi_heap_default` TLS pointers.

In `OmniWorld` Phase 1, cross-instance Copy-on-Write forking failed inside `PyObject_Malloc` until we binary-patched an extra Export Section (`__cow_g_24`, `__cow_g_215`) into `python313_cow.wasm`. Binary patching violates `CHK-02` and `LNG-17`.

---

## 3. Alternatives Evaluated

| Option | Verdict | Reason |
| --- | --- | --- |
| **A. Use `StoreObjects::as_u128_globals()` directly** | **Rejected** | Breaks when multiple `Instance`s share one `Store` (like our 16-thread `ThreadWorldPool`), wastes work on immutable globals, and is **memory-unsafe** if a module has mutable `FuncRef` globals pointing into another `Instance`'s `funcrefs` buffer! |
| **B. Auto-rewrite `.wasm` bytes at compile time to export all globals** | **Rejected** | Mutates `Module::exports()`, breaking ABI reflection, colliding export names, and invalidating existing `.wasmu` precompiled artifacts. |
| **C. Add per-`Instance` `MutableGlobalsSnapshot` (`snapshot_mutable_globals` / `restore_mutable_globals`)** | **Selected** | Zero `.wasm` or `.wasmu` changes; works with thousands of `Instance`s in one `Store`; filters strictly to mutable value-typed globals (`I32`, `I64`, `F32`, `F64`, `V128`) and atomically validates `(module_global_count, global_index, type, mutability)` before writing any `VMGlobalDefinition`. |

---

## 4. Pre-Code Blast-Radius Plan

- **Touched files:** Only 3 engine files (`lib/vm/src/instance/mod.rs`, `lib/vm/src/lib.rs`, `lib/engine/src/backend/sys/entities/instance.rs`, `lib/engine/src/entities/instance.rs`) + benchmark validation test on unmodified `python313.wasm`.
- **`VMOffsets` / `VMContext` binary layout:** **Untouched (`0` bytes changed)** — existing `.wasmu` artifacts and all three compilers (`Cranelift`, `LLVM`, `Singlepass`) remain 100% binary-compatible.
- **Safety against `FuncRef` / `ExternRef` aliasing:** If a module contains a mutable `FuncRef` or `ExternRef` global, `snapshot_mutable_globals` returns an explicit `Err` (or skips/flags unsupported reference globals) rather than copying raw pointers across `Instance`s.
