# Architecture overview

This repository is the Wasmer product: the `wasmer` CLI, the product C API
(`libwasmer`), the native SDK and its bindings, N-API, Swift, and WASIX. WASIX is
built as a Linux-compatible kernel for Wasm guests (WLK, the Wasmer Lightweight
Kernel) plus the glue that runs guests on the Wasmer engine. The engine itself
(compilers, VM, the `wasmer` Rust API and the engine's C API) is an external Git
dependency; see [engine.md](engine.md).

## Layering

A WASIX v2 guest makes a typed import call. The execution layer decodes its
arguments. The kernel's syscall entry checks seccomp and ptrace, then passes
accepted calls through the tracing layer to the implementation.

```text
guest (wasm32, guest/libc)
  │  typed import call, module `wasixv2`
  ▼
wasix-exec        decode arguments, suspend while pending, return-to-guest
  │  Syscalls trait
  ▼
SyscallEntry<Trace> seccomp and ptrace checks, syscall tracing
  │  Syscalls trait
  ▼
wlk-kernel      tasks, processes, signals, memory, IPC, terminals, sockets
  │
  ├── wlk-vfs   ── vfs-mem · vfs-host · vfs-overlay · vfs-package · vfs-web
  ├── wlk-vnet  ── vnet-host · vnet-switch · vnet-web
  └── wlk-host     executor, clocks, timers, entropy, byte streams
```

Everything from the layers down is plain Rust with no engine dependency and is
tested without Wasm. The execution and loading crates in `lib/wasix/` connect
this kernel to the engine. WASIX v1 and WASI preview1 guests enter through a second
execution ABI, the [v1 adapter](wasix1-adapter.md), and reach the same kernel.

Above the kernel, the native SDK (`lib/sdk/native`, package `wasmer-sdk`) is the
embedding API, and the CLI runs programs through it.

## Repository map

| Path | Responsibility |
| --- | --- |
| `lib/cli` | `wasmer` and `wasmer-headless` binaries; reaches the kernel only through the SDK ([sdk-and-cli.md](sdk-and-cli.md)) |
| `lib/sdk/native`, `lib/sdk/uniffi`, `lib/sdk/js`, `lib/sdk/python` | Native SDK, UniFFI, JavaScript and Python bindings |
| `lib/swift` | Swift embedding over the WASIX facade |
| `lib/c-api-wasix`, `lib/c-api-imports-extension` | The product `libwasmer` (the engine's C API plus `wasi_*`) and the `wasm_c_api_v0` import extension |
| `lib/extension` | `wasmer-extension`: the runtime-neutral trait host bindings implement ([extensions.md](extensions.md)) |
| `lib/napi`, `lib/gui`, `lib/webgpu`, `lib/media` | Submodules: N-API, and experimental windows, WebGPU and media host APIs |
| `lib/wasix/{runtime,exec,dylink,load,v1-adapter,codegen}` | Engine-facing WASIX crates and the ABI generator (table below) |
| `lib/asyncify` | `wasmer-asyncify`: drives a module's `asyncify_*` exports and the unwind/rewind loop |
| `lib/package`, `lib/package-sdk`, `lib/config`, `lib/backend-api`, `lib/module-cache` | Packages, registry and app configuration, the backend API client, module caching |
| `lib/wasix/v1-types` | Dev-only ABI oracle for the v1 adapter's layout tests |
| `wlk/` | The kernel workspace (sealed, see below) |
| `guest/libc` | The musl-based WASIX v2 libc and sysroot builder |
| `tests/integration`, `tests/wasix`, `tests/wasmer-argus` | Product integration tests, the guest test suite, registry crawler |

### Kernel and WASIX crates

| Crate | Directory | Responsibility |
| --- | --- | --- |
| `wlk-abi` | `wlk/crates/abi` | Guest-visible constants, errno values, flags and struct layouts (generated) |
| `wlk-syscalls` | `wlk/crates/syscalls` | The `Syscalls` trait, `Syscall` request enum, `Layer`/`Layered`, `Caller`, `UserMemory`, results and restarts, the return-to-guest `Control` interface |
| `wlk-wait` | `wlk/crates/wait` | Poll masks, wait queues, poll tables, blocking waits |
| `wlk-pages` | `wlk/crates/pages` | Host shared-memory objects (memfd, POSIX shm) and mapping them into linear memory |
| `wlk-host` | `wlk/crates/host` | `Host` and `Executor` traits; Tokio, web and browser hosts; browser assets ([host.md](host.md)) |
| `wlk-kernel` | `wlk/crates/kernel` | The kernel; implements `Syscalls` and `Control` ([kernel.md](kernel.md)) |
| `wlk-vfs` and `wlk-vfs-*` | `wlk/crates/vfs*` | VFS core and drivers: memory, host directory, overlay, WebC package, browser ([filesystems.md](filesystems.md)) |
| `wlk-vnet` and `wlk-vnet-*` | `wlk/crates/vnet*` | Socket-level network, host backend, virtual switch, browser relay ([networking.md](networking.md)) |
| `wlk-stdio-web` | `wlk/crates/stdio-web` | Bounded browser stdio transports |
| `wlk-trace` | `wlk/crates/trace` | Syscall tracing layer |
| `wlk-record` | `wlk/crates/record` | Bounded syscall and trajectory recording |
| `wlk-policy` | `wlk/crates/policy` | Reserved crate name |
| `wlk-checkpoint` | `wlk/crates/checkpoint` | [Coordinated machine and switch checkpoints](abi-and-codegen.md#recording-replay-and-checkpointing) |
| `wlk-native` | `wlk/crates/native` | Experimental runner for Linux x86-64 ELF programs over WLK ([native-runner.md](native-runner.md)) |
| `wasix-runtime` | `lib/wasix/runtime` | Embedding facade: assembles kernel, drivers, layers and exec, and boots a `Machine` |
| `wasix-exec` | `lib/wasix/exec` | Import shims, instances, suspension, asyncify, fork, return-to-guest ([execution.md](execution.md)) |
| `wasix-load` | `lib/wasix/load` | `ModuleLoader`: image identity, cache keys, module cache and compilation |
| `wasix-dylink` | `lib/wasix/dylink` | Side-module loading and linking ([README](../../lib/wasix/dylink/README.md)) |
| `wasix-v1-adapter` | `lib/wasix/v1-adapter` | The WASIX v1 / WASI preview1 ABI served over `Syscalls` |
| `wasix-v1-types` | `lib/wasix/v1-types` | WASIX v1 type definitions; dev-only ABI oracle for the v1 adapter's layout tests |
| `wasix-codegen` | `lib/wasix/codegen` | The canonical annotated WIT and the generator ([abi-and-codegen.md](abi-and-codegen.md)) |

### Crate names

A crate's prefix says which layer it belongs to, and its directory is the
package name without that prefix:

| Prefix | Layer | Directory |
| --- | --- | --- |
| `wlk-*` | The engine-free kernel workspace | `wlk/crates/<name>` |
| `wasix-*` | Everything else whose job is WASIX: the engine glue, the facade, the ABI generator and the guest suite (`wasix-tests`) | `lib/wasix/<name>`, `tests/wasix` |
| `wasix-v1-*` | WASIX v1 and WASI preview1 compatibility | `lib/wasix/v1-<name>` |
| `wasmer-*` | Crates that are not WASIX-specific: the product (CLI, SDKs, `libwasmer`), platform formats and services, engine-generic building blocks | `lib/<name>` |

Crate names do not carry the current ABI version. `wasixv2` names only the
guest ABI and what is built for it: the import module, the `wasm32-wasixv2`
target, the libc headers and sysroots, and the guest programs.

## Dependency rules

- No WLK crate depends on the engine. `wlk/scripts/check-engine-free.py`
  enforces this in the `wlk.yml` workflow.
- The kernel depends on no concrete filesystem driver or network backend and on
  no layer; drivers and backends are plugged in by the facade or the embedder.
- Layers depend only on `wlk-syscalls`, so they wrap any implementation,
  including fakes in tests.
- `wasix-exec` drives any `Syscalls` implementation through the
  return-to-guest interface and never reaches into kernel internals.
- Package and registry handling stays outside the kernel; it appears there only
  as the package filesystem driver.
- `lib/cli` depends on no `wlk-*` or `wasix-*` crate; everything it needs from WASIX comes
  through `wasmer-sdk` ([sdk-and-cli.md](sdk-and-cli.md#the-cli-names-no-kernel-crate)).

## The sealed kernel workspace

`wlk/` is its own Cargo workspace, excluded from the root one, with its own
toolchain pin, lockfile, formatting, Clippy and CI (`wlk.yml`). Root crates
consume WLK crates by path. Root `make lint` does not cover it; see
[../workflows/testing.md](../workflows/testing.md) for how to test it.

## ABI and code generation

`lib/wasix/codegen` owns the canonical ABI as annotated WIT. It generates the
kernel side (`wlk/crates/{abi,syscalls}`), the engine glue in `lib/wasix/exec`,
and the guest C glue in `guest/libc`. Drift tests keep all of them in sync, so an
ABI change is a single commit spanning WIT, kernel, import shim, libc and tests.
See [abi-and-codegen.md](abi-and-codegen.md) and
[../workflows/abi-changes.md](../workflows/abi-changes.md).

## Submodules and external repositories

| What | Where | Notes |
| --- | --- | --- |
| Engine | wasmerio/wasmer-engine, Git dependency pinned by `Cargo.lock` | [engine.md](engine.md), [engine-development.md](../workflows/engine-development.md) |
| N-API | `lib/napi` submodule (wasmerio/napi, branch `next`) | Has a nested QuickJS submodule |
| GUI, WebGPU, media | `lib/gui`, `lib/webgpu`, `lib/media` submodules (branch `next`, private) | Cargo needs all three to load the workspace; `lib/webgpu` is a workspace of its own because its default backend needs Dawn |
| Test fixtures | `wasmer-test-files`, `tests/wasix/upstream/*` submodules | `update = none`: opt-in, see [testing.md](../workflows/testing.md) |
| Guest libc | `guest/libc`, tracked source | Imported from wasix-org/libc2 |

The submodule extensions take the engine and `lib/extension` from this checkout.
See [../workflows/build.md](../workflows/build.md) for checkout commands.

## Where to go next

- How a guest runs: [execution.md](execution.md), then [kernel.md](kernel.md).
- What Linux behaviour to expect and where it stops:
  [compatibility.md](compatibility.md).
- Embedding: [sdk-and-cli.md](sdk-and-cli.md), [extensions.md](extensions.md),
  [browser.md](browser.md).
