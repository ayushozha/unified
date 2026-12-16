# Browser embedding

WASIX v2 runs in a browser as Rust compiled to `wasm32-unknown-unknown`, with
Wasmer's JavaScript backend executing the guest. Two embeddings exist:

- **`@wasmer/sdk`** ([`lib/sdk/js`](../../lib/sdk/js/README.md)) is the product
  SDK for browsers and Node.js. Its `wasmer-sdk-js` bindings give the native
  Rust SDK a `wasmer_sdk::Runtime` built on their own Web Worker pool, which
  implements `wlk_host::{Host, Executor}`. See
  [sdk-and-cli.md](sdk-and-cli.md).
- **The shared-runtime browser facade** is the `wasix_runtime::browser` module plus
  the coordinator and workers in `wlk-host`'s `browser` feature and the web
  drivers. It is an SDK-neutral Rust embedding API, exercised by the source
  example and the browser test suites. Most of this document describes it.

Both use the same kernel, exec layer and memory-copy service. To build and run
the browser suites, see [browser-testing.md](../workflows/browser-testing.md).

## Components

| Path | Role |
| --- | --- |
| `wlk/crates/host/src/browser/` (`browser` feature) | `BrowserExecutor`, `Parker`, `block_on`, `future_to_promise`, worker admission and retirement; JS `bootstrap.js`, `coordinator.js`, `worker.js`, `timer-driver.js` |
| `wlk/crates/host/src/web_host.rs` | `WebHost` (single JS event loop, no guest threads) and `BrowserHost` (threaded, off-worker timers) |
| `lib/wasix/runtime/src/browser.rs` | `configure_browser`, `builder`, `network`, `spawn`, `Run`; re-exports `Session`, `Streams`, `WebFs`, `directory` |
| `lib/wasix/runtime/src/browser/relay.rs` | `browser::relay::connect` for the classic WebSocket relay |
| `lib/wasix/exec/src/memory/` | foreign guest-memory access through a pure-JS copy worker (`client.js`, `operations.js`, `copy-worker.js`) |
| [`wlk/crates/vfs-web`](../../wlk/crates/vfs-web/README.md) | shared directories and the object-ID filesystem provider protocol |
| [`wlk/crates/vnet-web`](../../wlk/crates/vnet-web/README.md) | `WebBackend` and `Driver`: vnet backend over an external transport (classic relay, WISP-style providers) |
| [`wlk/crates/stdio-web`](../../wlk/crates/stdio-web/README.md) | bounded stdio queues, console, and a Web Streams adapter (`web-streams.mjs`) |
| `lib/wasix/v1-adapter/src/http/browser.rs` | WASIX v1 HTTP import backed by `fetch` (`fetch-driver.js`) |
| `lib/wasix/runtime/tests/browser/io-driver.js` | the independent I/O worker module that owns WebSockets and `fetch` |
| `lib/wasix/runtime/examples/browser-facade.rs` | the source example and fixture embedding used by the facade lifecycle and guest fixture tests |

### Feature flags

Build the facade with `--no-default-features --features browser,wasix1`:

| `wasix-runtime` feature | Enables |
| --- | --- |
| `js` | the engine's JavaScript backend for exec, dylink, load and wasix1 |
| `web` | `wlk-host/web` (`WebHost`, JS clocks and entropy) |
| `browser-drivers` | `vfs-web`, `vnet-web` and `stdio-web`; also usable in native tests without the JS engine |
| `browser` | all of the above plus `wlk-host/browser` and the `wasix_runtime::browser` module |

The browser graph contains no Tokio, mio, native VM or compiler backend.
`lib/wasix/runtime/tests/browser/check-features.py` enforces that with
`cargo tree`. `make check-wasixv2-wasm` runs compile-only checks of each
browser feature set in separate Cargo invocations, because feature unification
in one invocation could hide a native dependency or a missing `js`/`web`
feature. Compiling a host driver for wasm does not mean it works in a browser.

### The threaded runtime artifact

The runtime is one wasm module instantiated on every worker against one shared
`WebAssembly.Memory`. `wlk/crates/host/tests/browser/build.sh` produces it:

- It rebuilds std with `+atomics,+bulk-memory,+mutable-globals` on a pinned
  nightly (`-Z build-std`) and links with imported shared memory: 4 MiB
  initial, 256 MiB maximum, independent of guest memory limits.
- It builds `--release` with debug assertions, overflow checks and line tables,
  because unoptimized async state machines overflow the worker stacks.
- `wasm-bindgen --target web` emits `runtime.js`/`runtime_bg.wasm`. The CLI
  version must equal the `wasm-bindgen` version in `Cargo.lock`; the script
  refuses any other.
- `inspect.mjs` checks shared memory and TLS exports in the output and writes
  `limits.js` with the exact memory limits, so the page does not guess them.
- Each additional worker gets a bindgen-allocated 1 MiB shadow stack and its
  own runtime TLS.

**Why the std patch.** Rust std leaves wasm TLS destructors uncalled, and
bindgen's `__wbindgen_thread_destroy` frees TLS storage and the stack without
running them. `prepare-std.py` copies `rust-src` into the target directory and
adds a wasm/atomics-only export that runs the std destructor list and thread
cleanup. Installed toolchains are not modified. Retirement order on a worker is
`browser_retire` (engine teardown and std cleanup), then bindgen destruction,
then worker close. The first instance runs on the linker's stack, so it
retires last and its TLS goes with the discarded heap.

`lib/wasix/runtime/tests/browser/build.sh` wraps that script for the facade
example and adds the memory-copy, I/O and HTTP driver assets.

## Worker model

The page owns `fetch`, presentation and the asynchronous coordinator handle.
No kernel work runs on the page. The page calls `startCoordinator` from
`bootstrap.js`; the coordinator worker is then the only creator of runtime
workers.

| Worker | Runs | May block |
| --- | --- | --- |
| task | guest calls; admitted through `BrowserExecutor` | yes |
| service | kernel drivers (TTY pump, relay driver); reserved capacity via `.services()` | yes |
| timer | one per runtime, created before `ready`; a `setTimeout` alarm that calls `browser_timers_tick` | no |
| I/O (`io-driver.js`) | WebSockets and `fetch`, completing bounded queues through short exports | no |
| memory copy | pure JS; copies between guest memories and the runtime heap | no |

All runtime workers share one Rust heap. `CLONE_VM` threads share guest memory;
fork creates a copied guest memory. Neither `Store` nor `Instance` crosses
workers: `configure_browser`, which bootstrap's `configure` option must name,
installs `ObjectHooks` that move engine `Module`/`Memory` handles between
workers as object envelopes. A worker imports the envelope before it
acknowledges admission.

Rules that follow from blocking workers:

- A worker parked in `Atomics.wait` cannot service Promises or JS timers. That
  includes a JSPI task worker while its guest is in a syscall. Prefetch
  Promise-based sources, including exec images supplied by an embedder
  `Loader`, on an independent event loop.
- Wakers set shared readiness and sequence words and notify the owning worker;
  they never call another worker's wasm-bindgen task queue. `Parker` users
  snapshot the sequence before polling and park on that snapshot.
- Guest futexes remain kernel futexes; runtime parking words are never guest
  addresses.
- Admission is bounded and fails promptly at the limit rather than queueing, so
  a child never waits behind a parent it must unblock. Service admission failure
  is fatal: the kernel's `spawn_local` fallback is not allowed on a blocking
  worker.

**Realm refresh.** Unregistering a JS root does not make an isolate collect
dead engine wrappers. To bound that without a GC API, the coordinator replaces
a task realm on its next admission after 32 starts, only when
`browser_can_retire` reports no live shared engine objects. It replaces the
memory-copy realm after eight unregistrations, handing live state to the
replacement over a private `MessageChannel`. Root and service workers are kept.

**Failure.** A trap or unexpected death of an accepted worker poisons the
runtime: shared locks and allocator state cannot be trusted. The coordinator
terminates every worker and sends `fatal`; the embedder must fail every Machine
on that runtime and never reuse the heap. Infrastructure failure is never
reported as a process exit.

**Normal shutdown.** Stop Machines, drain tasks and output, drop their owners,
call `BrowserExecutor::close`, then send `shutdown` once workers are idle.
`shutdown-busy` refuses early teardown; `stopped` confirms that every worker
retired. A runtime `Memory` serves one coordinator lifetime; create a fresh one
for a new runtime.

## Execution profiles: blocking and JSPI

`BrowserExecutor` has two task profiles:

- `BrowserExecutor::new(task_limit, service_limit)` drives futures by blocking
  the worker with `Atomics.wait`.
- `BrowserExecutor::with_jspi(task_limit, service_limit)` drives them through an
  owner-local Promise driver. It returns `io::ErrorKind::Unsupported` when JSPI
  is unavailable. Its `.services()` view stays blocking.

On the current engine, a guest's imports are async host functions, which the
JavaScript backend can make only with JSPI, and exec enters a guest through
`call_async`, JSPI's `WebAssembly.promising`. Guests therefore run only on the
JSPI profile: `browser::spawn` refuses an executor without JSPI, and
`Abis::configure_store` (`lib/wasix/exec/src/abi.rs`) refuses a JavaScript
store on a worker without JSPI. The blocking profile remains in use for service
workers and for runtime-only smokes. Running guests without JSPI needs an engine
that makes async imports without it, and a synchronous guest entry in exec
([SYNC-SYSCALLS.md](../SYNC-SYSCALLS.md)).

A syscall import does not suspend its guest on a task worker. It parks the
worker in `Atomics.wait` (`wlk_host::browser::block_on`, chosen through
`wlk_host::can_block`) until the syscall's waker fires, and goes on polling the
worker's own tasks meanwhile. What a syscall waits for completes on other
workers: timers on the timer worker, sockets and `fetch` on the I/O worker,
kernel drivers on service workers, copies on the memory-copy worker. So a guest
the host re-entered through a synchronous call, such as an N-API callback,
waits in a syscall rather than trapping. Only `context_create`,
`context_switch` and extension imports suspend through JSPI.

Using the JSPI profile:

- Pass the same executor to `browser::builder` and `browser::spawn`; the Machine
  configures each initial, thread, fork and exec `Store` before creating its
  imports, and a mismatched profile fails before the task is published.
- Bootstrap with `disableJSPI: false`. A root entry that returns a Promise is
  posted as `{ type: "entry", jspi: true, ... }` and returns
  `wlk_host::browser::future_to_promise(owned_future)` from a synchronous
  export. Avoid wasm-bindgen `async` exports: the threaded executor behind them
  uses `Atomics.waitAsync` or creates helper workers.
- Dropping a Promise waiter does not cancel the invocation; cancel through
  `Run` and the task lifecycle.
- The engine drives an import's future with wasm-bindgen's executor, which
  needs `Atomics.waitAsync` on a threaded build (or creates helper workers
  without it). The profile therefore needs `Atomics.waitAsync`.

## Deployment contract

Serve a secure context with `Cross-Origin-Opener-Policy: same-origin` and
`Cross-Origin-Embedder-Policy: require-corp`. Resources from other origins need
CORS or CORP, and CSP must allow the worker and module URLs. Required:

- `SharedArrayBuffer`, shared Wasm memory and `Atomics.wait` in workers;
- JSPI and `Atomics.waitAsync` on guest workers (see above);
- Wasm exception handling for guests built with exceptions;
- an asyncify build of any guest that forks, independently of JSPI.

Bundle these from one build, and never mix them with runtime Wasm from another
commit:

| Asset | Source |
| --- | --- |
| `runtime.js`, `runtime_bg.wasm`, bindgen snippets | `wasm-bindgen` output |
| `limits.js` | `inspect.mjs` |
| `bootstrap.js`, `coordinator.js`, `worker.js`, `timer-driver.js` | `wlk/crates/host/src/browser/` |
| `memory/{client,operations,copy-worker}.js` | `lib/wasix/exec/src/memory/` |
| `io-driver.js` (relay or HTTP), `http-fetch-driver.js` (v1 HTTP) | `lib/wasix/runtime/tests/browser/`, `lib/wasix/v1-adapter/src/http/fetch-driver.js` |

Bootstrap from the page:

```js
import { startCoordinator } from "./bootstrap.js";
const coordinator = await startCoordinator({
    module,                      // compiled runtime module, not a guest
    memory,                      // shared runtime memory sized from limits.js
    bindingsUrl,                 // the embedding's wasm-bindgen web module
    configure: "configure_browser",
    taskLimit: 64, serviceLimit: 8, prewarm: 2, servicePrewarm: 2,
    memoryCopyUrl: new URL("./memory/copy-worker.js", import.meta.url).href,
    ioModuleUrl: new URL("./io-driver.js", import.meta.url).href,
    disableJSPI: false,
    signal,                      // optional AbortSignal; aborting discards the heap
}, onCoordinatorMessage);
```

`ready` means bootstrap, TLS and prewarmed workers are ready. A non-browser
embedder may pass a third argument `{ baseURL, createWorker(url, options) }`
instead of relying on page globals. Aborting `signal` takes the whole-heap
abort path; it does not kill one Machine.

## Assembling a Machine

On the owning Rust worker:

```rust
let executor = BrowserExecutor::with_jspi(64, 8)?;
let host = Arc::new(BrowserHost::new(executor.clone())?);
let machine = wasix_runtime::browser::builder(
    Arc::new(host.services()), executor.clone(), network,
).user(credentials).build();
```

The kernel `Host` uses reserved service workers; exec uses the task executor.
Each `builder` call boots a separate kernel with its own task tree, root and
network namespace. The example in `lib/wasix/runtime/examples/browser-facade.rs`
shows full assembly; `lib/wasix/runtime/examples/browser/run.js` and `index.html`
show the JavaScript side.

### Running a program

`browser::spawn(machine, &executor, engine, module, config)` publishes the
kernel task before it returns a `Run`, so an immediate kill cannot race process
creation. Then:

- `Run::wait` supports repeated and concurrent waits; a dropped wait
  unregisters.
- `Run::signaller` routes signals, resize and hangup through the kernel.
- `Run::kill` shuts down the Machine's whole process tree. Give each sandbox run
  its own Machine.
- Dropping an unfinished `Run` sends `SIGKILL`.

Report completion only after: both outputs consumed concurrently while the
guest runs, process exit, remaining descendants shut down, `Session::finish`
awaited while still reading, and both outputs drained to EOF.

### Packages

`Package::from_bytes` accepts WEBC v3 and migrates v2 in memory.
`with_dependency` supplies resolved dependencies; `install_packages` installs
the root and extra packages through the package and overlay filesystems (first
command name wins; dependency volumes sit under root volumes).
`prepare_command` selects the entrypoint or a named command, merges
args/env/cwd with explicit caller values winning, and returns the `/bin` path
for `Machine::run_file`. Registry resolution, authentication, caching and
progress belong to the embedder; the SDK implements them.

### Directories

`browser::directory` (`wlk_vfs_web::memory`) creates a shared in-memory
directory. Keep its `Arc<WebFs>` and mount it into any number of Machines with
`Machine::mount`; it outlives processes. `populate_directory`
(`lib/wasix/runtime/src/directory.rs`) fills a fresh mount from a byte snapshot,
validating names before mutation and preserving symlinks unfollowed. The
embedder can edit the tree through VFS with explicit credentials and root.
Other storage implements the `vfs-web` provider protocol; see
[filesystems.md](filesystems.md).

### Standard I/O and terminals

`browser::Session::new(capacity)` returns the session, a `Stdio` for
`ProcessConfig` and bounded `Streams`. Writes are partial; a full queue parks a
Rust waker rather than a JS Promise. For a terminal, use `session.console(size)`
and forward raw key bytes: `0x03` is Ctrl-C and `0x04` is terminal EOF. Line
editing, echo and job-control signals stay in the kernel's line discipline.
Closing stdin is a hangup, not Ctrl-D. `stdio-web/web-streams.mjs` adapts the
endpoints to Web Streams on the coordinator side. Details are in the
[stdio-web README](../../wlk/crates/stdio-web/README.md).

### Networking

- `browser::network(config, limits, capabilities)` returns a `Net` and a
  `Driver` for an embedder-supplied transport, for example a WISP provider.
  Run the driver on an independent event loop.
- `browser::relay::connect` connects to the classic WebSocket relay. Set
  `ioModuleUrl` to `io-driver.js`; the codec and driver run on a reserved
  service worker and exchange bounded whole frames with the I/O worker. Stop
  the Machine before awaiting `Relay::shutdown`.
- `wlk-vnet-switch` connects Machines inside one runtime without any host
  transport.

Capabilities are explicit: the stock relay cannot signal FIN versus reset,
empty UDP datagrams or host send errors, and WISP carries TCP and DNS only.
See [networking.md](networking.md) and
[`RELAY-FIDELITY.md`](../../wlk/crates/vnet-web/RELAY-FIDELITY.md).

### WASIX v1 HTTP

With `wasix1`, `MachineBuilder::wasix1_http_provider` grants guests the v1 HTTP
import. In the browser, install `wasix_runtime::wasix1_http::browser::FetchProvider`
with its request, response and in-flight bounds, and serve `io-driver.js` next
to `http-fetch-driver.js`. Requests run on the I/O worker; dropping the pending
future aborts the request. The browser still enforces origin, CORS, forbidden
headers and opaque responses, so an explicit bounded redirect count returns a
capability error. This grant is independent of the socket relay.

### Clocks, timers and entropy

`BrowserHost` reads `performance.timeOrigin + performance.now()` onto one
runtime-wide epoch and clamps backward samples; realtime comes from `Date`.
Sleeps go to a bounded queue (65536 live waits) ordered by expiry, serviced by
the timer worker's single alarm. An expiry never fires before its soft
deadline. Dropping a sleep removes its registration synchronously. Entropy
uses `crypto.getRandomValues` in 64 KiB chunks through a non-shared scratch
array, because Web Crypto rejects `SharedArrayBuffer` views.

### Foreign memory

`ForeignMemory` keeps the synchronous `SharedMappings::attach_memory` contract.
A worker holding the guest `Memory` copies directly. Otherwise it posts a
request into its slot and waits for the memory-copy worker, which copies
between guest memory and the borrowed buffer in the runtime heap without ever
running Rust or taking a kernel lock. A copy-service error or timeout is a
runtime `fatal`, never `EFAULT`, and the caller never returns into Rust while
the service might still write the borrowed buffer. Details are in
[`lib/wasix/exec/tests/browser/README.md`](../../lib/wasix/exec/tests/browser/README.md).

## Current limitations

- **Table function types.** The pinned JS engine knows types for exported functions, active
  element initializers and host-created functions. Other entries populated at runtime may
  have no type metadata. Reflection,
  dynamic invocation and signal callback registration return `EOPNOTSUPP` for those entries;
  they never report the engine's placeholder `() -> ()` as a real or cacheable signature.
  A known signature remains usable, including a real empty signature. Libc warns once when
  a program installs a handler after unavailable signal registration and keeps running.
  Supporting those runtime-populated callbacks requires verified engine type metadata;
  source table-stability analysis alone cannot supply their current signatures.
- **The no-JSPI profile does not run guests** on the current engine. The fixture
  runner (`tests/wasix/browser/run.mjs`) and the source example
  (`run.js`) use that profile, so the allowlisted guest fixtures do not run in a
  browser today and CI's fixture job is disabled. CI runs the facade lifecycle
  tests on the JSPI profile.
- **Memory protection.** The JS backend cannot enforce guest `mprotect` or guard
  pages, and cannot alias ranges across separately forked linear memories.
  Threads sharing one memory are coherent; copied `MAP_SHARED` mappings
  synchronize at `msync`, I/O and unmap. Shared-page-backed AIO and
  `io_uring` rings are unavailable.
- **CPU time** uses active wall time; there are no per-thread CPU clocks.
- **Background tabs** can delay timers. A sleep never completes early, but there
  is no upper bound on lateness, and page freezing or discard is not handled.
- **Interruption.** A signal is delivered when a guest thread next returns from
  a syscall. Nothing terminates a worker that computes without syscalls; see
  [execution.md](execution.md).
- **Worker reclamation.** In Chromium the coordinator worker has been observed
  to survive normal shutdown, and a timer worker to survive timer-driver death;
  Firefox reclaims every worker. `tests/wasix/browser/worker-close.mjs`
  reproduces the Chromium case without running runtime Rust.
- **Storage.** There are no native host paths. Only the in-memory provider
  exists; OPFS and the File System Access API are not implemented.
- **Networking.** Stock-relay and WISP limits are listed under
  [Networking](#networking).
