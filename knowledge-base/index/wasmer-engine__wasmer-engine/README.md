# Crate Index: `wasmer-engine` (`vendor/wasmer-engine/lib/engine`)

- **Source tree:** `wasmer-engine` · **Files:** `152` · **Lines:** `48060` · **Functions:** `2540` (`1502` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/backend/js/boundary.rs` | 105 | 4 (1) | `unsafe`, `panics` | Keeps a thread's call state consistent across JavaScript exceptions. |
| `src/backend/js/entities/engine.rs` | 82 | 10 (8) | `panics` | The engine for the JavaScript runtime. |
| `src/backend/js/entities/exception.rs` | 13 | 0 (0) | `unsafe` | Data types, functions and traits for `js` runtime's `Exception` implementation. |
| `src/backend/js/entities/external.rs` | 128 | 12 (8) | `unsafe`, `panics` | A WebAssembly `extern ref` in `js`. |
| `src/backend/js/entities/function/async_host.rs` | 139 | 8 (2) | `unsafe` | Async host functions on the JavaScript backend, whose host functions take |
| `src/backend/js/entities/function/env.rs` | 206 | 22 (13) | `unsafe`, `panics` | An opaque reference to a function environment. |
| `src/backend/js/entities/function/mod.rs` | 1101 | 49 (25) | `unsafe`, `panics` | A function that calls `f` with an array of the arguments it is |
| `src/backend/js/entities/function/numeric.rs` | 263 | 30 (10) | — | Calls that pass nothing but numbers. |
| `src/backend/js/entities/function/typed.rs` | 194 | 6 (3) | `unsafe` | Native Functions. |
| `src/backend/js/entities/global.rs` | 174 | 11 (10) | `unsafe`, `globals`, `panics` | A WebAssembly `global` in `js`. |
| `src/backend/js/entities/instance.rs` | 104 | 6 (6) | `unsafe`, `panics` | A WebAssembly `instance` in `js`. |
| `src/backend/js/entities/memory/buffer.rs` | 83 | 4 (4) | `unsafe` | Underlying buffer for a memory. |
| `src/backend/js/entities/memory/js.rs` | 41 | 2 (2) | — | [MDN documentation](https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/WebAssemb |
| `src/backend/js/entities/memory/mod.rs` | 323 | 22 (16) | `unsafe`, `panics` | — |
| `src/backend/js/entities/memory/view.rs` | 362 | 19 (18) | `unsafe`, `panics` | A WebAssembly `memory` view. |
| `src/backend/js/entities/mod.rs` | 12 | 0 (0) | — | — |
| `src/backend/js/entities/module.rs` | 811 | 33 (22) | `unsafe`, `panics` | — |
| `src/backend/js/entities/store/handle.rs` | 159 | 19 (12) | `unsafe`, `panics` | Handle to an object managed by a context. |
| `src/backend/js/entities/store/mod.rs` | 71 | 7 (6) | — | What this backend keeps beside a store's allocation: the store's guest |
| `src/backend/js/entities/store/obj.rs` | 143 | 14 (9) | `globals`, `tables`, `panics` | Trait to represent an object managed by a context. This is implemented on |
| `src/backend/js/entities/table.rs` | 283 | 23 (18) | `unsafe`, `tables`, `panics` | The error of an exception that JavaScript threw. |
| `src/backend/js/entities/tag.rs` | 86 | 6 (6) | `unsafe`, `panics` | A WebAssembly `tag` in the `js` runtime. |
| `src/backend/js/error.rs` | 376 | 28 (10) | `unsafe`, `panics` | A struct representing a Trap |
| `src/backend/js/guard.rs` | 127 | 12 (6) | `panics` | The JavaScript guest guard. |
| `src/backend/js/jspi.rs` | 1251 | 51 (13) | `unsafe`, `panics` | Async calls on the JavaScript backend, through JSPI. |
| `src/backend/js/lent.rs` | 694 | 28 (7) | `unsafe`, `panics` | The store a host function runs with. |
| `src/backend/js/mod.rs` | 20 | 0 (0) | — | Data types, functions and traits for the `js` backend. |
| `src/backend/js/utils/convert.rs` | 448 | 25 (4) | `unsafe`, `globals`, `tables`, `panics` | Convert the given type to a [`JsValue`]. |
| `src/backend/js/utils/js_handle.rs` | 222 | 14 (7) | `panics` | A handle that lets you detect thread-safety issues when passing a |
| `src/backend/js/utils/mod.rs` | 11 | 0 (0) | — | — |
| `src/backend/js/utils/shared_handle.rs` | 526 | 28 (10) | `unsafe`, `locks`, `panics` | Shared Rust ownership with worker-local JavaScript references. |
| `src/backend/js/vm/external.rs` | 88 | 5 (4) | `unsafe`, `globals`, `tables`, `panics` | The value of an export passed from one instance to another in the `js` VM. |
| `src/backend/js/vm/function.rs` | 236 | 22 (13) | `unsafe`, `panics` | — |
| `src/backend/js/vm/global.rs` | 19 | 1 (1) | `unsafe`, `globals` | The VM Global type |
| `src/backend/js/vm/memory.rs` | 226 | 13 (6) | `unsafe`, `panics` | Represents linear memory that is managed by the javascript runtime |
| `src/backend/js/vm/mod.rs` | 50 | 2 (2) | `unsafe`, `globals`, `tables`, `panics` | The type of instances in the `js` VM. |
| `src/backend/js/vm/table.rs` | 24 | 2 (2) | `unsafe`, `tables` | The VM Table type |
| `src/backend/js/vm/tag.rs` | 19 | 1 (1) | `unsafe` | The VM Tag type |
| `src/backend/mod.rs` | 144 | 4 (0) | `panics` | This submodule has the concrete definitions for all the available implenters of the WebAssembly |
| `src/backend/sys/async_runtime.rs` | 1096 | 57 (10) | `unsafe`, `panics` | Native async calls: `Function::call_async` runs its guest on a Wasm stack |
| `src/backend/sys/entities/engine.rs` | 299 | 30 (6) | `unsafe`, `panics` | Data types, functions and traits for `sys` runtime's `Engine` implementation. |
| `src/backend/sys/entities/exception.rs` | 108 | 7 (6) | `unsafe`, `panics` | Data types, functions and traits for `sys` runtime's `Exception` implementation. |
| `src/backend/sys/entities/external.rs` | 76 | 6 (6) | `unsafe` | Data types, functions and traits for `sys` runtime's `ExternRef` implementation. |
| `src/backend/sys/entities/function/env.rs` | 233 | 24 (13) | `unsafe`, `panics` | An opaque reference to a function environment. |
| `src/backend/sys/entities/function/mod.rs` | 1918 | 57 (24) | `unsafe`, `panics` | Data types, functions and traits for `sys` runtime's `Function` implementation |
| `src/backend/sys/entities/function/typed.rs` | 233 | 4 (3) | `unsafe` | Enters `anyfunc` once through its call trampoline, with the store |
| `src/backend/sys/entities/global.rs` | 120 | 8 (7) | `unsafe`, `globals` | Data types, functions and traits for `sys` runtime's `Global` implementation. |
| `src/backend/sys/entities/instance.rs` | 263 | 12 (8) | `panics` | Data types, functions and traits for `sys` runtime's `Instance` implementation. |
| `src/backend/sys/entities/memory/copy.rs` | 339 | 14 (2) | `unsafe` | Copies between host buffers and guest memory that other threads may be |
| `src/backend/sys/entities/memory/mod.rs` | 476 | 38 (21) | `unsafe`, `panics` | Data types, functions and traits for `sys` runtime's `Memory` implementation. |
| `src/backend/sys/entities/memory/view.rs` | 230 | 16 (16) | `unsafe`, `panics` | A WebAssembly `memory` view. |
| `src/backend/sys/entities/mod.rs` | 12 | 0 (0) | — | — |
| `src/backend/sys/entities/module.rs` | 315 | 24 (21) | `unsafe`, `panics` | Data types, functions and traits for `sys` runtime's `Module` implementation. |
| `src/backend/sys/entities/store/mod.rs` | 121 | 13 (7) | `panics` | Data types, functions and traits for `sys` runtime's `Store` implementation. |
| `src/backend/sys/entities/store/obj.rs` | 27 | 3 (3) | `panics` | Consume store objects into [`crate::backend::sys::store::StoreObjects`]. |
| `src/backend/sys/entities/table.rs` | 422 | 27 (21) | `unsafe`, `tables`, `panics` | Data types, functions and traits for `sys` runtime's `Table` implementation. |
| `src/backend/sys/entities/tag.rs` | 76 | 6 (5) | `unsafe` | Data types, functions and traits for `sys` runtime's `Tag` implementation. |
| `src/backend/sys/error.rs` | 25 | 2 (0) | `panics` | — |
| `src/backend/sys/mod.rs` | 32 | 0 (0) | — | Data types, functions and traits for the `sys` runtime. |
| `src/backend/sys/tunables.rs` | 335 | 10 (0) | `unsafe`, `tables`, `panics` | — |
| `src/backend/sys/vm.rs` | 92 | 4 (3) | `globals`, `tables` | The `vm` module re-exports wasmer-vm types. |
| `src/backend/v8/async_call.rs` | 180 | 9 (3) | `unsafe`, `locks` | Async calls on the V8 backend. |
| `src/backend/v8/bindings.rs` | 8 | 0 (0) | — | — |
| `src/backend/v8/entities/engine.rs` | 127 | 14 (10) | `unsafe`, `locks`, `panics` | Data types, functions and traits for `sys` runtime's `Engine` implementation. |
| `src/backend/v8/entities/exception.rs` | 28 | 1 (1) | `unsafe`, `panics` | Data types, functions and traits for `sys` runtime's `Tag` implementation. |
| `src/backend/v8/entities/external.rs` | 47 | 6 (6) | `unsafe`, `panics` | Data types, functions and traits for `v8` runtime's `ExternRef` implementation. |
| `src/backend/v8/entities/function/async_host.rs` | 139 | 8 (2) | `unsafe` | Async host functions on the V8 backend, whose host functions take |
| `src/backend/v8/entities/function/env.rs` | 206 | 22 (13) | `unsafe`, `panics` | An opaque reference to a function environment. |
| `src/backend/v8/entities/function/mod.rs` | 872 | 24 (17) | `unsafe`, `panics` | Data types, functions and traits for `v8` runtime's `Function` implementation. |
| `src/backend/v8/entities/function/typed.rs` | 152 | 3 (3) | `unsafe` | Native Functions. |
| `src/backend/v8/entities/global.rs` | 145 | 7 (7) | `unsafe`, `globals` | Data types, functions and traits for `v8` runtime's `Global` implementation. |
| `src/backend/v8/entities/instance.rs` | 165 | 7 (4) | `unsafe`, `panics` | Data types, functions and traits for `v8` runtime's `Function` implementation. |
| `src/backend/v8/entities/memory/mod.rs` | 430 | 23 (18) | `unsafe`, `panics` | Data types, functions and traits for `v8` runtime's `Memory` implementation. |
| `src/backend/v8/entities/memory/view.rs` | 226 | 16 (16) | `unsafe`, `panics` | A WebAssembly `memory` view. |
| `src/backend/v8/entities/mod.rs` | 44 | 2 (1) | `panics` | This thread, kept: asking the standard library takes longer than a |
| `src/backend/v8/entities/module.rs` | 353 | 22 (17) | `unsafe`, `panics` | Data types, functions and traits for `v8` runtime's `Module` implementation. |
| `src/backend/v8/entities/store/mod.rs` | 124 | 15 (12) | `unsafe`, `panics` | Data types, functions and traits for `v8` runtime's `Store` implementation. |
| `src/backend/v8/entities/store/obj.rs` | 286 | 32 (21) | `unsafe`, `globals`, `tables`, `panics` | Consume [`self`] into [`crate::backend::v8::store::StoreObjects`]. |
| `src/backend/v8/entities/table.rs` | 301 | 19 (19) | `unsafe`, `tables`, `panics` | Data types, functions and traits for `v8` runtime's `Table` implementation. |
| `src/backend/v8/entities/tag.rs` | 108 | 5 (5) | `unsafe` | Data types, functions and traits for `v8` runtime's `Tag` implementation. |
| `src/backend/v8/error.rs` | 186 | 13 (8) | `unsafe`, `panics` | A struct representing a Trap |
| `src/backend/v8/mod.rs` | 22 | 1 (1) | — | Data types, functions and traits for the `v8` backend. |
| `src/backend/v8/utils/convert.rs` | 270 | 15 (0) | `unsafe`, `panics` | Utilities to convert between `v8` and `wasmer-engine` values |
| `src/backend/v8/utils/mod.rs` | 2 | 0 (0) | — | — |
| `src/backend/v8/vm/env.rs` | 34 | 4 (4) | — | Underlying FunctionEnvironment used by a `VMFunction`. |
| `src/backend/v8/vm/mod.rs` | 227 | 12 (9) | `unsafe`, `globals`, `tables`, `panics` | — |
| `src/entities/artifact_cache_and_dag.rs` | 2539 | 98 (56) | `unsafe`, `locks`, `panics` | Content-Addressed Multi-Process `.wasmu` Artifact Cache (`ENG-20`), `BLAKE3` `4 KiB` |
| `src/entities/cow_vfs.rs` | 3279 | 105 (70) | — | Copy-on-Write Inode Virtual Filesystem Overlay, Two-Level POSIX/WASI Open-File-Description |
| `src/entities/engine/engine_ref.rs` | 68 | 8 (2) | — | A temporary handle to an [`Engine`]. |
| `src/entities/engine/inner.rs` | 55 | 2 (1) | `panics` | Returns the deterministic id of this engine. |
| `src/entities/engine/mod.rs` | 153 | 7 (6) | — | Defines the [`self::Engine`] type and useful traits and data types to interact with an engine. |
| `src/entities/exception/inner.rs` | 95 | 6 (6) | — | Only `sys` has exceptions. Elsewhere [`BackendException::new`] refuses to |
| `src/entities/exception/mod.rs` | 88 | 6 (6) | — | A WebAssembly `exception` instance. |
| `src/entities/exports.rs` | 341 | 32 (21) | `panics` | The `ExportError` can happen when trying to get a specific |
| `src/entities/external/extref/inner.rs` | 119 | 6 (6) | `unsafe` | Make a new extern reference |
| `src/entities/external/extref/mod.rs` | 84 | 7 (6) | `unsafe`, `panics` | An opaque reference to some data. This reference can be passed through Wasm. |
| `src/entities/external/mod.rs` | 131 | 12 (4) | — | Converts a `VMExtern` to an [`Extern`] of the given store. |
| `src/entities/function/async_call.rs` | 504 | 17 (4) | `unsafe` | The future of an async call, and what can make one. |
| `src/entities/function/async_host.rs` | 526 | 15 (7) | `unsafe` | Async host functions: [`AsyncEnv`], [`AsyncHostFunction`] and |
| `src/entities/function/call_wrapper.rs` | 134 | 15 (2) | — | Host code that runs around a call into WebAssembly. |
| `src/entities/function/deferred.rs` | 77 | 4 (3) | — | [`Deferred`]: the results of a call, or a future for them. |
| `src/entities/function/env/inner.rs` | 218 | 16 (11) | — | An opaque reference to a function environment. |
| `src/entities/function/env/mod.rs` | 156 | 18 (13) | `panics` | An opaque reference to a function environment. |
| `src/entities/function/host/imp.rs` | 146 | 6 (0) | `panics` | — |
| `src/entities/function/host/mod.rs` | 57 | 3 (0) | `panics` | The `HostFunction` trait represents the set of functions that |
| `src/entities/function/inner.rs` | 579 | 20 (19) | `unsafe`, `panics` | — |
| `src/entities/function/mod.rs` | 691 | 25 (24) | `unsafe`, `panics` | Defines the [`Function`] and [`HostFunction`] types and useful traits and data types to |
| `src/entities/global/inner.rs` | 168 | 7 (7) | `globals`, `panics` | Create a global with the initial [`Value`] and the provided [`Mutability`]. |
| `src/entities/global/mod.rs` | 194 | 9 (8) | `globals`, `panics` | A WebAssembly `global` instance. |
| `src/entities/imports.rs` | 542 | 28 (10) | `globals`, `panics` | The import module contains the implementation data structures and helper functions used to |
| `src/entities/instance.rs` | 493 | 21 (20) | `globals` | Portable snapshot of all mutable value-typed globals (imported and non-exported internal |
| `src/entities/memory/buffer/inner.rs` | 78 | 6 (6) | `panics` | — |
| `src/entities/memory/buffer/mod.rs` | 48 | 6 (6) | — | Underlying buffer for a memory. |
| `src/entities/memory/inner.rs` | 275 | 13 (13) | `panics` | Creates a new host [`BackendMemory`] from the provided [`MemoryType`]. |
| `src/entities/memory/location.rs` | 51 | 6 (1) | — | Location in a WebAssembly memory. |
| `src/entities/memory/mod.rs` | 303 | 19 (18) | `panics` | — |
| `src/entities/memory/shared.rs` | 248 | 25 (17) | `panics` | A detached handle to shared linear memory, attachable to multiple stores and threads. |
| `src/entities/memory/view/inner.rs` | 279 | 16 (16) | `unsafe` | — |
| `src/entities/memory/view/mod.rs` | 171 | 16 (16) | `unsafe` | A WebAssembly `memory` view. |
| `src/entities/mod.rs` | 80 | 0 (0) | — | This module defines data types, functions and traits used to describe and interact with |
| `src/entities/module/inner.rs` | 618 | 20 (18) | `unsafe` | Defines the [`BackendModule`] data type and various useful traits and data types to interact with |
| `src/entities/module/mod.rs` | 463 | 19 (17) | `unsafe` | Defines the [`Module`] data type and various useful traits and data types to interact with a |
| `src/entities/store/async_.rs` | 887 | 49 (28) | `unsafe`, `panics` | How async calls reach their store. |
| `src/entities/store/context.rs` | 590 | 29 (14) | `unsafe`, `panics` | Thread-local storage for the stores executing on a thread. |
| `src/entities/store/inner.rs` | 168 | 17 (8) | — | We require the context to have a fixed memory address for its lifetime since |
| `src/entities/store/mod.rs` | 352 | 31 (20) | `unsafe`, `globals`, `tables` | Defines the [`Store`] data type and various useful traits and data types to interact with a |
| `src/entities/store/obj.rs` | 279 | 17 (17) | `globals`, `tables`, `panics` | Snapshot of live vs. high-water slot capacity and aggregate table-element usage in a [`crate::Store`]. |
| `src/entities/store/store_ref.rs` | 350 | 40 (27) | `unsafe`, `tables` | How a handle reached its store. |
| `src/entities/table/inner.rs` | 293 | 15 (14) | `tables`, `panics` | The typed form of `element`, which `table` gave for `index`: what every |
| `src/entities/table/mod.rs` | 464 | 23 (21) | `tables`, `panics` | Portable symbolic reference to a WebAssembly or imported function owned by a |
| `src/entities/tag/inner.rs` | 91 | 6 (5) | — | Create a new tag with event of type P -> [], that is a function that takes parameters `P` |
| `src/entities/tag/mod.rs` | 72 | 6 (5) | — | A WebAssembly `tag` instance. |
| `src/entities/trap.rs` | 112 | 8 (6) | `panics` | An enumeration of all the trap kinds supported by the runtimes. |
| `src/entities/value.rs` | 633 | 41 (9) | `unsafe`, `panics` | WebAssembly computations manipulate values of basic value types: |
| `src/entities/world_checkpoint.rs` | 2158 | 61 (43) | `unsafe`, `panics` | Persistent, versioned, `BLAKE3`-authenticated, sparse compressed, and incremental |
| `src/entities/world_hibernation.rs` | 1168 | 31 (9) | — | Scale-to-zero hibernation images for [`WorldSlot`]s (`AGT-21`). |
| `src/entities/world_slot.rs` | 799 | 48 (44) | `mmap-cow`, `panics` | Engine-native Copy-on-Write [`WorldSlot`] and [`WorldExecutor`] multiplexer (`ENG-15` / `ENG-02`). |
| `src/error.rs` | 543 | 29 (16) | `panics` | The WebAssembly.LinkError object indicates an error during |
| `src/lib.rs` | 538 | 0 (0) | `panics` | — |
| `src/utils/into_bytes.rs` | 64 | 9 (0) | — | Convert binary data into [`bytes::Bytes`]. |
| `src/utils/macros/backend.rs` | 51 | 0 (0) | — | Automatically generate "backend" types. |
| `src/utils/macros/mod.rs` | 2 | 0 (0) | — | — |
| `src/utils/mem/access.rs` | 369 | 26 (16) | `unsafe`, `panics` | — |
| `src/utils/mem/mod.rs` | 421 | 34 (27) | `unsafe`, `panics` | Error for invalid [`Memory`][crate::Memory] access. |
| `src/utils/mem/ptr.rs` | 279 | 22 (15) | `unsafe`, `panics` | Alias for `WasmPtr<T, Memory64>. |
| `src/utils/mod.rs` | 20 | 0 (0) | — | Useful data types, functions and traits used throughout the crate to interact with WebAssembly |
| `src/utils/native/convert.rs` | 1086 | 112 (0) | `unsafe`, `panics` | `NativeWasmTypeInto` performs conversions from and into `NativeWasmType` |
| `src/utils/native/mod.rs` | 8 | 0 (0) | — | Traits and implementations used to convert between native values and WebAssembly ones. |
| `src/utils/native/typed_func.rs` | 215 | 7 (7) | `unsafe`, `panics` | Native Functions. |
| `src/utils/polyfill.rs` | 941 | 47 (40) | `panics` | Polyfill skeleton that traverses the whole WebAssembly module and |
| `src/vm/impls.rs` | 115 | 8 (7) | `panics` | Converts the `VMFuncRef` into a `RawValue`. |
| `src/vm/mod.rs` | 47 | 0 (0) | — | This module defines traits to handle abstractions created by the runtimes. |
