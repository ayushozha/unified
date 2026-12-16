# Extensions

An extension gives a guest more than plain WebAssembly does. WASIX is one; so
are the experimental host APIs (windows, WebGPU, audio and video), N-API, and
the wasm C API. A sandbox takes all of them through one method:

```rust
let sandbox = client
    .sandboxes()
    .create()
    .extension(Wasix::new().user(0, 0).dns(Dns::Host)) // the sandbox's runner
    .extension(gui.extension())                        // an instance extension
    .package(python)
    .await?;
```

There are two kinds, because they do different things:

| | Instance extension | Runner |
| --- | --- | --- |
| Does | Adds imports to an instance | Runs a program: compiles it, creates every instance, ends them |
| Sees | One instance at a time | The whole launch: program, arguments, streams, resources, instance extensions |
| How many apply | All of them, in order | One per sandbox |
| Trait | `wasmer_extension::InstanceExtension` | `Runner`, private to the SDK |
| Examples | GUI, WebGPU, media, N-API, wasm C API | WASIX |

The sandbox owns the packages, files, environment, mounts and network.
The default runner, `wasmer_sdk::wasix::Wasix`, configures the kernel user,
init process, DNS and v1 HTTP client. It is available with the SDK's default
`wasix` feature.

## Why WASIX is a runner, not an instance extension

An instance extension's contract is: add imports to an instance, get the instance
and its memory, let go at the end. WASIX needs three things that contract does
not give:

- **It reads a module's bytes.** An `execve`d image and a `dlopen`ed library are
  guest files that the machine's loader compiles, and the dynamic linker reads a
  library's linking metadata. An instance extension first sees a module that is
  already compiled.
- **It creates instances.** A thread is a new instance on the same memory; so is
  each side of a `fork`, each `execve`d image and each `dlopen`ed library. Each
  must get the other instance extensions, which is why the runner takes the
  list of them.
- **It owns the entry call.** WASIX imports are async host functions. The entry
  runs inside a loop that unwinds and rewinds the guest, delivers signals on the
  way back into it, and replaces the image on `execve`. A caller that just calls
  `_start` cannot do that.

## Instance extensions

`lib/extension` (`wasmer-extension`) holds the contract and depends only on the
engine API. It names no runtime.

| Item | Role |
| --- | --- |
| `InstanceExtension` | Declares the imports it provides (`provides_import`), adds them for one instance (`prepare_imports`), and returns that instance's attachment |
| `InstanceAttachment` | Configures an instance with memory after instantiation and before its entry call. Releases store-owned resources at teardown |
| `InstanceContext` | What the instantiating runtime offers: whether work is pending for the instance's thread (a signal, a kill), and how far its memory may grow |
| `PendingWork` | The pending-work probe a binding polls while it waits |
| `CommandScope`, `CommandRequests`, `EngineChange`, `ModuleCompiler`, `ScopeError` | Requests made for a whole command; see below |

An import called by a Wasm start function can run before its attachment has
been configured. The engine executes the start function during instantiation.
The [extension traits](../../lib/extension/src/lib.rs) specify the lifecycle:

- During preparation, preserve existing imports, avoid guest calls and clean
  up partial work on error.
- Configuration requires memory. An instance without memory skips that step,
  and deactivation must work even after partial configuration.
- Keep store references non-owning. The store already retains the prepared
  state, so an owning reference back to it creates a cycle.

On the kernel side, one adapter in `lib/wasix/exec/src/instantiation.rs` runs every
instance extension on each instance a machine creates: a process's main module,
its threads, `execve`d images and side modules. It does so through the machine's
own `wasix_exec::InstantiationHook<S>`, which a machine takes with
`MachineBuilder::instantiation_hook`. A binding that has to read the kernel's side
of an instance implements `InstantiationHook` instead; a binding that needs none
of it implements `InstanceExtension` and stays runtime-independent.

An extension may declare `preserves_table_signatures` only after a host-side audit: throughout
its lifetime it must neither change existing guest slots' signatures nor expose those tables
to unverified writers. The default is false and disables WASIX reflection caching; this is
not a guest assertion or a per-call check. The wasm C-API extension opts in because its
caller table is retained only for callback lookup and is never placed in the C-API guest
handle map. Tables created through that API are independent. A dependency update that
exposes the caller table must revoke this guarantee.

`SandboxBuilder::extension` shares one instance extension among every command of
the sandbox. `extension_per_command` makes one per command, which then owns what
the command opens and ends with it.

### Extensions made for a command

What a binding needs before the first instance exists, or for all of a command's
instances at once, it asks for when it is made. The factory given to
`extension_per_command` receives the command's `CommandScope`, and the runner reads
what was asked for (`CommandRequests`) as it starts the command:

| Request | What the WASIX runner does |
| --- | --- |
| `configure_engines(fingerprint, change)` | Gives the command engines of its own: copies of the client's, each passed through `change`. The command also gets an in-memory module cache of its own over the client's cache directory, where `fingerprint` keys its modules apart |
| `on_kill(stop)` | Calls `stop` when the command is killed and has not ended, after the `SIGKILL` |
| `guest_stack_size(bytes)` | Runs the command's guest threads on stacks of at least that size (`MachineBuilder::task_executor`). Native clients only |
| `compiler()` | Binds the returned `ModuleCompiler` to the command's loader, which compiles what it is given as it is, on the command's engines and through its cache. Native clients only |

The scope lives in `wasmer-extension`, so a binding makes its requests without
depending on the SDK. A command whose extensions ask for nothing runs on the
client's engines and module cache and on the host's default stacks.

A request goes on the scope rather than on `InstanceExtension` because it belongs
to a command, not to one instance, and because the C API's need (a compiler per
command) does not fit a per-instance method.

## The runner

`Command::spawn` resolves the command and builds its streams, then starts the
sandbox's runner through the private contract in `lib/sdk/native/src/runner.rs`:

| Item | Role |
| --- | --- |
| `Runner::prepare(&Package)` | Works out what the runner installs a package from, and keeps it on the package |
| `Runner::start(Launch)` | Starts the program, giving every instance it creates the extensions. On failure it has released what it built |
| `Runner::probe_tcp(port)` | Whether a guest listens on a TCP port, for `Sandbox::ports`: one connection through a provider's network, or a question to the sandbox's own network |
| `Runner::close()` | Releases what the runner holds for the sandbox |
| `Launch` | The `Command`, the resolved `Program` (a package command, a guest path, or a supplied module), the sandbox's packages (the program's own first), the guest's ends of the streams, the terminal, the instance extensions, and the `CommandRequests` |
| `Started` | A `Running` handle, whether the program has a console, and a `finished` future that completes with the status once the runner released everything |
| `Running` | `id`, `exited`, `signal`, `signal_foreground`, `foreground_pending`, `hang_up_console`, `resize_console`, `cancel` (stops what the program does outside itself, such as its network), `kill`, `release` |

`Process`, `ProcessHandle`, capture, pipes, timeouts and `close` are in the SDK
core and name no kernel type. The WASIX side is `lib/sdk/native/src/wasix/mod.rs`.
`Running` stays behind a trait object so that the `Send` proof of the runner's
handles is checked once, not by every crate that awaits a process.

`Runner` belongs to the SDK, not to `wasmer-extension`, because what it receives
is made of SDK things (streams, packages, filesystems). `Launch` carries the whole
`Command`, which is the widest part of the contract and the reason the trait is
private: `Wasix` is the one runner an embedder can name.

### Packages and the runner

A package is neutral data: its resolution and the containers of its dependency
tree, as `wasmer-package` types. Loading one calls nothing of WASIX's.
`Runner::prepare` stores the runner's view (for WASIX, the `ResolvedLayout`) in a
slot the core does not read (`PackageInner::prepared`), worked out once per
package and shared by every sandbox. A sandbox asks its runner as a package joins
it, at creation and in `install_package`, so it never holds a package its runner
cannot install.

## Plain WebAssembly

Plain WebAssembly, a module with no system interface, runs outside the sandbox:
`PlainInstance::new(&mut store, &module, &extensions)` (`lib/sdk/native/src/plain.rs`)
adds each extension's imports in order, instantiates, gives each extension the
instance and its `memory` export, and lets go of them in reverse on `close`. A
start function runs during instantiation, before the extensions have the
instance.

`wasmer run` asks `Wasix::runs_module` whether a module is WASIX's and runs the
others itself with `PlainInstance` and the same list of instance extensions.
Plain modules are not routed through a sandbox runner because:

- **WASIX does not run every import-free module.** It runs them by the WASI
  command convention, which needs an exported memory. `wasmer run` runs modules
  without one (`tests/examples/fib.wat`, the `wasm_file_with_no_abi` test).
- **`wasmer run` prints what a function returns.** A process has a status and
  streams, not return values.

So the only plain-WebAssembly API on the runner side is the query on `Wasix`.

## The `wasix` feature

Everything in the SDK that names the WASIX machine is under
`lib/sdk/native/src/wasix/`: the runner, the machine's configuration, the compiler
and its caches, and the adapters from the SDK's filesystem and network traits to
the kernel's. The kernel workspace provides two kinds of crate, and the SDK uses
both:

- **The machine:** the `wasix-runtime` facade and `wasix-load`, and through them the
  engine glue, dynamic linker, syscalls and kernel. The `wasix` feature gates
  these crates and the module.
- **Library layers** with no engine and no syscalls. They stay in the core
  because public SDK API is written in them:

| Public API | Layer | Implemented or called by |
| --- | --- | --- |
| `Runtime::host() -> Arc<dyn Host>` | `wlk-host` | The JS bindings implement `Host` and `Executor` |
| Pipes and captures as `ByteSource` and `ByteSink` | `wlk-host` | The core's own streams |
| `Directory`, the default workspace | `wlk-vfs`, `wlk-vfs-mem` | Every sandbox |
| `NetworkProvider` and its traits | `wlk-vnet`, `wlk-wait`, `wlk-abi` | Embedders' providers; `HostNetwork` |
| `network_rules` (`NetworkRules`, `Direction`) | `wlk-vnet` | The CLI |

Removing these too would need SDK-owned traits for the executor, streams and
network, and another in-memory filesystem, changing public API that the JS
bindings and embedders implement.

How the boundary is kept:

- A dependency on `wasmer-sdk` with `default-features = false` must name `wasix`
  to run programs. The CLI, the UniFFI bindings and the JS bindings do.
- `make lint-packages` (part of `make lint`) runs clippy on the SDK with
  `--no-default-features --features sys` in its own Cargo invocation, so nothing
  outside `src/wasix/` can name the machine crates.
- Without the feature, what the core only prepares for a runner is marked
  `allow(dead_code)` item by item, and tests that run a program are gated on the
  feature. `cargo test -p wasmer-sdk --no-default-features --features sys` runs
  the rest.

The SDK's other features are `sys` (the native host: tokio, Cranelift, host
sockets, on-disk caches) and `js` (the WASIX runner on Wasmer's JavaScript engine). The SDK
has no feature per binding: an embedder gives N-API and the C API as extensions.

## N-API and the wasm C API

Both are instance extensions made for each command, because each needs something
one instance cannot give:

| Extension | Needs | Asks the scope for |
| --- | --- | --- |
| N-API | Guest memory charged to its context's budget, which the engine's tunables do | `configure_engines` |
| N-API | A kill that stops JavaScript: a JS loop makes no system call, so no signal reaches it | `on_kill` |
| N-API | A deep stack: V8 runs on the guest's thread, below the machine's frames | `guest_stack_size` |
| wasm C API | To compile the modules a guest hands `wasm_module_new` as the command's own are compiled | `compiler` |

Each crate makes its requests in one constructor, so an embedder writes one line
per extension:

```rust
let sandbox = client
    .sandboxes()
    .create()
    .extension_per_command(WasmCapiExtension::for_command)
    .extension_per_command(|scope| NapiExtension::for_command(NapiCtx::default(), scope))
    .package(node)
    .await?;
```

A context the embedder made itself (to set a budget, or to stop the JavaScript
from outside) is captured by that closure.

| Embedder | wasm C API | N-API |
| --- | --- | --- |
| `wasmer run` | Always | With the CLI's `napi-v8` feature, when a program of the run imports it or `--experimental-napi` asks |
| UniFFI bindings (`lib/sdk/uniffi`) | With `sys`, the default | With its `napi-v8` feature |
| JS bindings | No | Per command when the sandbox grants `napi` |
| N-API's standalone runner (`lib/napi/src/cli.rs`) | Always | Always, on its caller's context |

`WasmCapiExtension` lives in `lib/c-api-imports-extension`; `NapiExtension` in the
`lib/napi` submodule (`wasmer-napi`, feature `extension`), whose standalone
runner and tests also run their guests in an SDK sandbox. `wasmer-napi` depends on
no machine crate for its library.

A command with engines of its own does not share compiled modules in memory with
other commands, only on disk. That cost is why `wasmer run` gives N-API only when
needed (`Run::give_napi` in `lib/cli/src/commands/run/extensions.rs`): when the
module it was given, or a module that a command of the run's packages runs,
imports from a module whose name starts with `napi` (`Package::imports_from`,
`module_imports_from`). `--experimental-napi` gives it regardless, for modules the
run cannot see before it starts, such as one a guest starts from a mounted
directory. A plain module has no command and so no scope; `wasmer run` gives it
`NapiExtension::new`, whose engine charges no budget.

## Host APIs: windows, WebGPU, media

`lib/gui`, `lib/webgpu` and `lib/media` are private submodules
(wasmerio/gui, wasmerio/webgpu, wasmerio/media, `next` branches). Each provides an
instance extension, takes the engine and `lib/extension` from this checkout, and
is optional in the CLI. Cargo needs all three checked out to load the workspace.
`lib/webgpu` is a workspace of its own, excluded from the root, because its default
backend needs a Dawn build.

The CLI builds the list of extensions a run enables (`Run::extensions` in
`lib/cli/src/commands/run/extensions.rs`) and hands the same list to the sandbox or
to `PlainInstance`:

| CLI feature | Option | Extension |
| --- | --- | --- |
| `gui` (`gui-window` for desktop windows) | `--experimental-gui` | `GuiCtx::extension()` |
| `webgpu` (`webgpu-window` for windowed surfaces) | `--experimental-webgpu` | `WebGpuCtx::extension()` |
| `media` | `--experimental-media` | `MediaExtension`; only macOS has a host, elsewhere calls answer "not implemented" |
| `napi-v8` | automatic, or `--experimental-napi` | `NapiExtension` |

Build instructions are in [build.md](../workflows/build.md). A guest that waits in
one of these APIs holds its thread and checks `PendingWork` periodically; a signal
or kill otherwise reaches a guest only at a system call (see
[execution.md](execution.md)). While one is pending, waits in WebGPU and media
return at once.

## Other embeddings

The JS SDK uses the Rust SDK on `wasm32`. Its [sandbox options](../../lib/sdk/js/README.md#browser-extensions)
grant GUI, WebGPU, N-API and media independently. Each guest thread instantiates
its module on a worker. The SDK uses the same per-command extension hooks as
the CLI to stop GUI and GPU waits on termination. Page-owned canvases stay
behind a sandbox-scoped message bridge. An offscreen canvas can instead be
transferred directly to the guest worker.

The GUI and WebGPU standalone runners assemble a machine directly. An embedder
that creates its own instances can use the manual N-API or wasm C API runtime
hooks wrapped by the corresponding extensions.

A `PlainInstance` has no command scope or asynchronous interruption mechanism.
A call that loops in guest code can occupy the calling thread indefinitely.
