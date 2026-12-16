# Threaded browser executor

This harness tests the shared-runtime worker executor in `src/browser/` on its
own: bootstrap, admission, wakers, timers, TLS cleanup and shutdown, without a
kernel or guest program. It is separate from the single-event-loop `WebHost`.
The harness removes JSPI in every worker and uses blocking task workers with
`Atomics.wait`.

The architecture is described in
[docs/architecture/browser.md](../../../../../docs/architecture/browser.md);
running all browser suites is covered in
[docs/workflows/browser-testing.md](../../../../../docs/workflows/browser-testing.md).

## Build and run

Prerequisites: the nightly pinned in `build.sh` with `rust-src`, Node 22 or
later, Chromium, and a `wasm-bindgen` CLI matching `wasm-bindgen` in
`Cargo.lock`. Install the nightly without changing defaults. From `wlk/`:

```sh
rustup toolchain install nightly-2026-08-08 --profile minimal \
  --component rust-src --target wasm32-unknown-unknown
export CARGO_TARGET_DIR=/absolute/target-dir
export WASM_BINDGEN=/path/to/wasm-bindgen
bash crates/host/tests/browser/build.sh
node crates/host/tests/browser/run.mjs "$CARGO_TARGET_DIR/browser"
node --test crates/host/tests/browser/protocol.test.mjs
```

`CHROME` overrides the runner's `/usr/bin/google-chrome`. The runner serves the
assets on localhost with COOP/COEP, uses a temporary browser profile and
removes it on exit. A missing browser or required capability fails the run. No
test needs internet access. Generated Wasm and assets stay in
`CARGO_TARGET_DIR`; do not commit them.

`build.sh` rebuilds std with atomics, bulk memory and mutable globals, imports
shared runtime memory (4 MiB initial, 256 MiB maximum, independent of guest
limits) and runs `wasm-bindgen --target web`. It builds `--release` with debug
assertions, because unoptimized async state machines overflow worker stacks.
`inspect.mjs` checks the artifact and emits `limits.js` with the generated
memory limits. Each additional worker gets a 1 MiB shadow stack and separate
runtime TLS.

The same script runs focused Rust wasm tests with the real threaded std:

```sh
WASIX_BROWSER_PACKAGE=wasix-runtime WASIX_BROWSER_FEATURES=browser,wasix1 \
WASIX_BROWSER_TEST=browser_retirement_js \
CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=/path/to/wasm-bindgen-test-runner \
bash crates/host/tests/browser/build.sh
```

Set `WASIX_BROWSER_WORKSPACE` to the repository root for packages outside
`wlk/`; `lib/wasix/runtime/tests/browser/build.sh` does that for the facade.

### Rust TLS cleanup

The pinned Rust std's `sys/thread_local/mod.rs:guard::enable` leaves wasm TLS
destructors uncalled. Bindgen's `__wbindgen_thread_destroy` frees TLS storage
and the allocated stack, but does not run that destructor list.
`prepare-std.py` copies `rust-src` under the target directory and adds a
wasm/atomics-only export calling the existing `destructors::run` and
`rt::thread_cleanup`. Its compiler wrapper points Cargo `build-std` at that
copy; installed toolchains are unchanged.

Normal retirement calls `browser_retire` (engine teardown and std cleanup), then
bindgen destruction, then closes the worker. The first instance uses the
linker's stack (`__stack_alloc == 0`), so it cannot use bindgen's stack free;
it retires last and its TLS goes with the discarded heap. Never reuse a stopped
heap. The browser test observes heap-owning TLS destructors on every worker
before termination; removing the std hook makes it fail.

## Integration boundary

Serve `bootstrap.js`, `coordinator.js`, `worker.js` and `timer-driver.js` as ES
modules next to the embedding crate's wasm-bindgen output. On the page:

```js
import { startCoordinator } from "./bootstrap.js";
const coordinator = await startCoordinator({
    module,                     // compiled threaded runtime, not a guest module
    memory,                     // shared runtime memory with artifact-derived limits
    bindingsUrl,                // embedding crate's wasm-bindgen web module URL
    workerUrl,                  // optional override for worker.js
    configure: "configure",     // optional synchronous Rust bootstrap export
    taskLimit: 64, serviceLimit: 4,
    prewarm: 2, servicePrewarm: 2,
}, onCoordinatorMessage);
```

A non-browser embedder can pass a third argument
`{ baseURL, createWorker(url, options) }`. `baseURL` must be absolute and the
factory returns a synchronous Worker-shaped object. It creates only the
coordinator, which still creates every other worker. The host object is never
cloned. Browser callers omit it and keep the secure-context and
cross-origin-isolation checks. When termination returns a native exit Promise,
a failed bootstrap joins it before rejecting; post-ready terminal messages
describe termination requests only, so a native embedding must join its
worker exit separately.

An optional `signal` cancels bootstrap and stays attached until disposal. An
already aborted signal creates no worker. Later cancellation takes the
whole-heap abort path, including task, service and memory-copy workers; it does
not kill one Machine. Bootstrap rejects with the signal's reason when the
coordinator attributes the discard with `ownerAbort: true`; unrelated worker
failures keep their own error. The signal is not cloned into workers.

Only the coordinator creates runtime workers. `ready` means bootstrap, TLS and
prewarmed resources are ready; no kernel work runs on the page. `entry`
messages invoke a synchronous export on the root worker.

`configure` should install `ObjectHooks` on each worker using the engine's
`prepare_shared_object_message`, `receive_shared_object_message` and shared
object collection. `prepare` captures an envelope locally; the receiver imports
it before acknowledging readiness. `collect` runs after each task and root
entry, and once all Rust workers are idle the coordinator sweeps every object
consumer, since an object's last owner may have dropped on another worker.
`teardown` releases worker-local roots before TLS cleanup. After 32 completed
starts, the next admission may replace a task realm when `browser_can_retire`
confirms zero live shared engine roots; the old realm retires before the
replacement boots, and the pending admission keeps its reservation. Root and
service workers are kept. The smoke moves a guest `Memory`; the host crate does
not depend on an engine.

`BrowserExecutor::new(task_limit, service_limit)` runs only on a bootstrapped
worker. Use its task view for exec and `.services()` for the kernel's timer and
TTY `ThreadStart`s. The views share admission state but reserve independent
capacity. A service admission failure is fatal and must not fall back to
`spawn_local`.

`browser::block_on(future)` polls on the calling worker and parks on
`Pending`. It supports nested drives and polls worker-local detached futures
without holding a lock or `RefCell` borrow across polls. Wakers set shared
readiness/sequence words and notify the owning worker; they never call a
foreign wasm-bindgen future queue. Local detached tasks are bounded at 1024;
`try_spawn_local` reports exhaustion. `Parker::{sequence,park,notify}` is the
primitive: snapshot the sequence **before** polling or registering, and park on
that snapshot after `Pending`.

`BrowserExecutor::with_jspi` uses an owner-local Promise driver and a
Promise-awaiting worker entry; its `.services()` view stays blocking. Register
the root driver before entering JSPI. Each async host import polls its provider
with a shared `Parker` waker through the Store's JSPI executor. Synchronous root
exports return `browser::future_to_promise(owned_future)`, which keeps the
driver alive when a consumer drops its waiter. Never hand a direct
wasm-bindgen task waker to a provider that may wake from another worker. The
coordinator registers exact `(worker, ticket, word, observed sequence)` waits,
rechecks after registration and routes changes to owner-local resolvers;
cancellation removes only that ticket. Root completion drains registered import
drivers and local tasks before releasing the worker.

Promises, `fetch`, module instantiation and JS timers must finish before
dispatch or run on independent I/O resources. A blocking service `ThreadStart`
is not a JS event loop: do not await `WebHost`'s `setTimeout` future there.
Guest futexes remain kernel futexes; runtime parking words are never guest
addresses. Linux references for the ordering are
`kernel/sched/wait.c:prepare_to_wait_event`,
`kernel/sched/core.c:try_to_wake_up` and
`kernel/kthread.c:kthread_create_on_node`.

## Admission and lifetime

A bounded reservation owns a boxed `ThreadStart` in the shared heap. Before
acceptance, bootstrap failure, envelope rejection or timeout drops it exactly
once. The coordinator acknowledges readiness only after instantiation, TLS
setup and envelope import; the source then publishes acceptance and commits
dispatch. IDs are never reused, so a delayed message cannot claim a
replacement closure.

At the configured limit, admission fails promptly: a child never queues behind
a parent it must unblock. Below the limit, the pool grows even while the caller
and its parent are blocked. Service capacity is independent. An atomic
compare-exchange arbitrates readiness against cancellation.

An accepted worker trap or unexpected death poisons the runtime and terminates
all workers. The page receives `fatal` and must fail every Machine on that
runtime. For normal shutdown, stop Machines, drain tasks and output, drop their
owners and call `BrowserExecutor::close`. Send `shutdown` only when workers are
idle: `shutdown-busy` refuses early teardown, and `stopped` acknowledges that
every worker retired, after which the coordinator closes itself. Drop the
embedder's module and memory references too. Abrupt termination is an
infrastructure failure, not a Linux exit.

## Clocks, timers and entropy

`BrowserHost::new(executor)` is constructed on a bootstrapped worker; use it for
execution and its `.services()` view for the kernel. `WebHost` remains a
single-event-loop host; never await its sleep on a parked worker.

Bootstrap creates one `timer` worker before `ready`, outside both admission
limits. It shares the runtime heap with its own TLS and stack, stays on its JS
event loop and never drives guests. It owns one `setTimeout` alarm whose
callbacks call `browser_timers_tick` and `browser_timers_pending`; embeddings
must keep those exports and serve `timer-driver.js` next to `worker.js`. Any
timer-worker failure fails the runtime.

Clock reads normalize `performance.timeOrigin` and `performance.now()` onto a
runtime-wide epoch and clamp backward samples under a shared lock. Realtime is
`Date`. There is no CPU clock, so active-wall-time accounting applies.

Sleeps go to a bounded queue (65536 live waits) ordered by hard expiry.
`sleep_until_range` expires the soft-ready prefix when the alarm runs, following
`kernel/time/hrtimer.c:__hrtimer_run_queues`. No expiry precedes its soft
deadline; browser throttling may delay it. Alarm delays round up and split at
2^31-1 ms. Dropping a sleep removes its registration synchronously; a shared
pending bit coalesces rearm requests, and generation checks discard stale
callbacks. Wakers run outside the queue lock.

Entropy uses `crypto.getRandomValues` in chunks of at most 65536 bytes through a
non-shared scratch array (Web Crypto rejects SAB views), then copies into the
runtime heap.

## Coverage

The browser harness tests two workers sharing an `Arc` and a guest SAB,
separate runtime TLS, foreign wakers, child admission under a parked parent,
service progress with all task slots occupied, idle reuse, admission errors,
accepted traps, TLS destructors, normal shutdown, the page heartbeat, timers
under a busy task, a raw Ctrl-C byte pump on a service worker, long-wait
cancellation, large entropy requests and SCTP association. Native tests cover
wake-before-wait, ownership, capacity, nested drives, bounded queues and the
fake-clock timer queue; Node tests cover coordinator races.
