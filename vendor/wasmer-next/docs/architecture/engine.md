# The engine

The WebAssembly engine is not in this repository. It lives in the public
[wasmerio/wasmer-engine](https://github.com/wasmerio/wasmer-engine) repository and
is consumed as a Git dependency. This document explains that split, how product
code uses the engine's async API, and the engine-related behaviour that product
code has to live with. [engine-development.md](../workflows/engine-development.md)
covers fetching, updating and patching the engine.

## What lives where

| wasmerio/wasmer-engine | This repository |
| --- | --- |
| The engine API (`wasmer-engine`), VM, types, derive, middlewares | CLI, product C API (`libwasmer` with `wasi_*`), N-API, SDKs, Swift |
| Compilers: Cranelift, LLVM, Singlepass, and the V8 and JavaScript backends | WASIX v2 integration: `lib/wasix/{api,exec,dylink,load,wasix1,codegen}` |
| The engine's C API (`wasmer-c-api`) and its import helpers (`wasmer-c-api-imports`) | `lib/asyncify` (`wasmer-asyncify`), the engine-level asyncify driver |
| Engine unit tests, WAST spec tests and `tests/ignores.txt`, Miri, fuzzing, backend tests | Product, integration and guest suites: CLI, C API, N-API, SDK, Swift, WASIX v2 |
| V8 provider build and archives | |

The WLK kernel (`wlk/`) depends on no engine crate at all; only the
engine-facing crates in `lib/wasix/` and the product crates do. See
[overview.md](overview.md).

## The Git dependency

The root `Cargo.toml` takes every engine package from one Git source, branch
`main`, and `Cargo.lock` pins the revision:

```toml
wasmer = { package = "wasmer-engine", git = "https://github.com/wasmerio/wasmer-runtime", branch = "main", default-features = false }
```

- **One source identity.** All engine packages (`wasmer-engine`, `wasmer-types`,
  `wasmer-vm`, `wasmer-compiler`, the three compiler crates, `wasmer-derive`,
  `wasmer-middlewares`, `wasmer-wast`, `wasmer-cache`, `wasmer-c-api`,
  `wasmer-c-api-imports`) must resolve to the same Git source and revision. Two identities of an engine
  type are two incompatible types.
- **The URL is the pre-rename one.** Cargo names the repository by its old URL,
  `https://github.com/wasmerio/wasmer-runtime`, which GitHub redirects. It can only
  change together with the `lib/webgpu` submodule, which uses the same source;
  otherwise Cargo sees two sources.
- **The API crate is renamed back.** The engine's API crate is the package
  `wasmer-engine`. The workspace dependency renames it to `wasmer` (and
  `wasmer-api` for the C API wrapper), so sources here write `use wasmer::` and
  features read `wasmer/sys`.
- **Toolchain.** The engine requires Rust 1.99 (`rust-toolchain.toml`) and, for the
  LLVM backend, LLVM 23.

`lib/webgpu` and `lib/napi` are separate manifests that take the engine from this
workspace. WLK keeps its own lockfile and is not affected by engine updates.

## The async API

The engine lends a store out one synchronous slice at a time, so nothing waits
for a store: a store in use is an immediate error, not a wait. WASIX v2 imports
are async host functions built on this. The product crates use it as follows:

| Concept | API |
| --- | --- |
| An import's environment | `&mut AsyncEnv<ExecEnv<S>>`, wrapped in `wasix_exec::ImportEnv` (`lib/wasix/exec/src/asyncify.rs`) |
| Reading or changing the environment | `env.with(\|env\| ..)`, one synchronous slice |
| A store several owners drive | `SharedStore`, from `Store::into_shared`; `store.try_with(\|store\| ..)` for a slice |
| A weak reference to an import's store | `FunctionEnv` plus `WeakSharedStore` |
| Whether two handles share a store | `SharedStore::ptr_eq` |
| Whether context switching is available | `wasix_exec::context_operations_supported(env)`: the store must be shared |
| Host access from an entry | `Entry::with_store` for a read-only view; `Entry::with_env` to change the store |

`ImportEnv` lets the helpers of one import (memory, function operations, the
dynamic linker) share the import's `AsyncEnv`. Each slice and each guest call
uses its own handle on it, so a helper can reach the instance while a guest call
of the same import waits. Two overlapping guest calls of one import are an error.

`wasix-exec` shares every store it runs, so contexts and host spawns (which
need a shared store) only constrain stores an embedder drives itself. A store
never leaves the thread that made it, and its calls nest.

Table slots are read with `wasix_exec::table_function`, which gives a
`Function` of any signature. `context_create` needs a `() -> ()` entry and reads
it with the engine's `Table::get_typed_function`.

The asyncify driver used for instrumented modules is `wasmer-asyncify`
(`lib/asyncify`); `AsyncifyFunction::call_async_asyncify` takes a `SharedStore`.

## Default-off features

`wasix-exec`, `wasix-v1-adapter` and the `wasix-runtime` facade carry two default-off
features for engine capabilities that the locked engine does not provide. With
them off, the native code paths take their fallbacks and the tests that need the
capability are ignored.

| Feature | Gates | State |
| --- | --- | --- |
| `host-memory` | Foreign memory access faults and private host pins | The engine has no such API; the code behind the feature does not build against the current engine |
| `native-invocation` | Native invocation and cleanup ownership | Runs use the shared cleanup path. The code behind the feature does not build against the current engine |

The engine's interrupt of a running guest is not a feature: it is always there on Unix
`sys` builds, and a kill uses it ([execution.md](execution.md#force-kill)). It stops guest code
only at polls the compiler emits on request: the CLI's engines (`backend.rs`, but on
Windows), the SDK's `native_engine` and tests' `interruptible_engine` set
`CompilerConfig::enable_host_interrupts(true)`. A module compiled without polls takes a kill
only at its next syscall. `Machine::run`, `Machine::run_process` and the kernel's usermode
helpers compile on `Engine::default()`, which has none.

## Behaviour notes

- **Host aborts.** A host function ends a guest invocation for host control flow
  with `wasix_exec::Abort` (`lib/wasix/exec/src/abort.rs`, re-exported from
  `wasix-runtime`). The engine does not know about it: on `sys` an `Abort` is a user
  trap that no guest exception handler catches (the only host error the engine
  throws into the guest is the guest's own uncaught exception). On the JavaScript
  backend a sync import's error is thrown as a trap.
- **Busy stores.** A slice taken from outside a guest call fails while the store
  is busy. `Entry::with_env`, `Entry::with_store` and their `Preparation` forms
  return the error, a task's end reports `ExecError::StoreBusy`, and an outside
  memory access reads a busy store as a fault. Cleanup steps with no caller to
  report to (deactivating instance hooks, releasing a context group, resetting a
  host entry, switching back to a vfork parent) log the error and stay undone. An
  import's own slice (`ImportEnv::with`) panics inside another slice of the same
  store.
- **Guest exceptions through dynamic imports.** A dynamic import that returns a
  guest exception throws it back into the guest, as a typed import does. The
  `clone`/`clone3` wrapper of an instrumented module is a dynamic async import, so
  `CLONE_VFORK` works there.
- **Browser.** The JavaScript backend runs async host functions only through
  JSPI, so browser guests need JSPI. On that backend `table_function` gives a
  JavaScript function of unknown signature as `() -> ()`, which `context_create`
  rejects. See [browser.md](browser.md).
- **Module cache layout.** Compiled modules are stored per engine as
  `{deterministic id}-v{artifact version}`. The id covers the compiler's
  middlewares but not the WebAssembly features, which do not change the code of a
  module they accept. An engine update that changes the id or version recompiles
  modules and leaves old directories on disk.
- **Artifacts.** The native artifact format is the only one. `wasmer run
  --experimental-artifact` is accepted, hidden, and warns that it has no effect.
- **Debugger registration.** The engine registers a module with gdb or lldb only
  when it loads the artifact from a file. `wasmer run --profiler gdb|lldb` warns
  that a module compiled in this run, or any module with the cache disabled, is
  not registered.
- **V8.** The V8 backend has no archive for `x86_64` musl, so the `Makefile`
  leaves V8 out of the test backends there.

## Current limitations

- **C API on V8.** The product C API's WASI layer exists only for native engines,
  so `wasi_env_new` fails on a V8 store (see [sdk-and-cli.md](sdk-and-cli.md#c-api)).
