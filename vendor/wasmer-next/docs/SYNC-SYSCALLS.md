# Synchronous syscalls

**Status:** stage 1 on native is implemented on branch
`feat/sync-syscalls-stage1` (2026-12-11); see
[Stage 1 on native: what was built](#stage-1-on-native-what-was-built). The
browser half is implemented for the facade's runtime workers, which still need
JSPI; see [Stage 1 in the browser: what was built](#stage-1-in-the-browser-what-was-built).
Making JSPI optional needs an engine change. Stage 2 and the engine track are
not started. The plan
builds on three open pull requests that block some waits of a guest that cannot
suspend: [wasmer-next#171](https://github.com/wasmerio/wasmer-next/pull/171)
(browser futex waits, an in-memory workspace that answers inline),
[wasmer-next#183](https://github.com/wasmerio/wasmer-next/pull/183) (native, and
the kick of a killed task) and
[wasmer-engine#171](https://github.com/wasmerio/wasmer-engine/pull/171)
(`sys::block_guests_that_cannot_suspend`). The two wasmer-next pull requests
are folded into the branch ([Folding #171 and #183](#folding-171-and-183)); they
are still open. File links point at `main` at
`cdaa986d01`; engine paths are in wasmerio/wasmer-engine at the locked revision
`6caa1e1`.

The owner's goal, stated on 2026-12-11: syscalls become fully synchronous,
because async suspension has broken the integration of Nauta and Edge.js. The
question raised with it, whether interrupts need async syscalls, is answered in
[Interrupts do not need async](#interrupts-do-not-need-async): they do not.

## Summary

A syscall import never suspends the guest. When the syscall has to wait, the
import parks the guest's host thread until the syscall's waker fires, as a Linux
syscall sleeps on its task's own kernel stack. The kernel's syscalls do not
change: the kernel stays plain async Rust, and its wait queues and wakers are
what make every wait interruptible. A waker that unparks a thread wakes a wait as well as one that
reschedules a task.

The work comes in two stages and a separate engine track:

1. **Stage 1, semantics.** A syscall import blocks its thread on a pending
   future instead of suspending the guest, through the engine's existing
   `Deferred` imports, so the engine does not change. The few imports that must
   suspend keep suspending. The `Syscalls` trait and
   the generated shims' bodies stay as they are; the kernel changes only where
   it shares a thread or stops a traced task. Every wait of a re-entered guest
   then works, not only the futex waits #171 covers.
2. **Stage 2, cost and simplicity.** The generated imports become synchronous
   host functions, exec loses its async drivers, and cancellation stops relying
   on dropping a future.
3. **Engine track: a resumable interrupt.** Busy guests take signals and stops
   at the engine's polls. This is missing today and is needed whatever happens
   to syscalls.

## Why

### Re-entered guests cannot suspend

Nauta (WebCore as a guest, with the page's JavaScript in the host's V8) and
Edge.js (Node.js as a guest on N-API) both re-enter the guest from host
JavaScript: a binding or N-API callback calls back into Wasm, and that Wasm
makes syscalls.

- In the browser, JSPI refuses to suspend through a JavaScript frame: the
  suspending import throws `WebAssembly.SuspendError`. The stack-switching
  proposal treats "no capturing of JavaScript frames" as a hard requirement from
  TC39 (WebAssembly/stack-switching#49), so no engine change can lift it.
- On `sys`, a guest entered with `Function::call` from inside an import runs on
  a nested entry that is never suspendable. A pending import traps with
  `YieldOutsideAsyncContext` (engine `lib/engine/src/backend/sys/async_runtime.rs`,
  `HostWait::CannotSuspend`). Suspending it would park the synchronous host
  frame that called it, which holds the store.
- The V8 backend cannot switch stacks at all, and refuses to wait in a guest
  entered synchronously (engine `lib/engine/src/backend/v8/async_call.rs`).

So any wait inside a callback fails: a malloc lock, `WTF::Lock`, `std::mutex`,
ICU's lock, a static-initialization guard, a `stat` that needs a provider round
trip. The trap unwinds the guest's frames without running their destructors.

The open pull requests block some of these waits. #171 blocks futex waits and
the PI table lock when the guest cannot suspend, and makes `sched_yield` return
at once (`set_thread_blocking`, browser only). In the browser, `ppoll`,
`epoll_pwait`, `nanosleep`, pipe, socket and terminal reads, `wait4`,
`sigtimedwait`, provider file I/O and 49 of the kernel's 57 internal
`.lock().await` sites (the other 8 are the PI table lock) still trap. #171 also
conflicts with `main` now. Engine #171 blocks every pending future of such a
guest, on native only; its blocking loop never checks the store's interrupt and
is not woken by it. Blocking per wait leaves gaps; blocking at the import covers
every wait at once.

### Interrupts do not need async

Linux makes syscalls interruptible while keeping them synchronous, and so do
gVisor, WAMR, V8 and the original Wasmer. Each needs three things, none of them
async:

| Need | Linux | Here | With blocking imports |
| --- | --- | --- | --- |
| A thread blocked in a syscall can be woken | `TASK_INTERRUPTIBLE`; `signal_wake_up_state` sets `TIF_SIGPENDING` and wakes the task; the wait returns `-ERESTARTSYS` | Kernel waits are woken through Rust wakers ([`wait.rs`](../wlk/crates/wait/src/wait.rs)), from any thread | Unchanged: the waker unparks the thread |
| A thread running guest code reaches a check | The timer interrupt, or `kick_process`'s IPI | The engine's polls at function entries and loop headers fault on the store's interrupt page | Unchanged: the polls and the interrupt do not depend on async; the engine's own interrupt tests use plain `call` |
| At the check, run the pending work and continue on the same stack | `exit_to_user_mode_loop` | Missing: the interrupt only kills ([Force kill](architecture/execution.md#force-kill)) | Still missing: the [engine track](#engine-track-a-resumable-interrupt) |

Prior art, each with blocking syscalls:

- **gVisor** writes syscalls as blocking Go. `Task.block` selects on the event,
  the task's interrupt channel and the deadline; `Task.Interrupt` wakes it and
  kicks a task running application code (`tgkill` under ptrace, a vCPU bounce
  under KVM).
- **WAMR** marks a blocking WASI call (`wasm_runtime_begin_blocking_op`) and
  ends it with `pthread_kill(SIGUSR1)`, installed without `SA_RESTART`, so the
  host syscall returns `EINTR`. Running code checks suspend flags in the
  interpreter and in AOT code.
- **V8**'s `RequestInterrupt` (which `TerminateExecution` uses) wakes a thread
  in `Atomics.wait`; Liftoff polls in prologues and loop headers.
- **The original Wasmer** (`~/Development/wasmer`, `lib/wasix/src/syscalls/mod.rs`)
  runs each syscall with `block_on` on the calling thread. `__asyncify`'s
  `SignalPoller` subscribes the waker to the thread's signals and returns
  `EINTR` when one arrives. Its "deep sleep", which unwinds the guest with
  asyncify to free the thread, was an opt-in optimization.
- **Wasmtime**'s epoch callback can return `Continue` (keep running on the same
  stack, with a synchronous entry), `Interrupt` (trap) or `Yield`. Only `Yield`
  needs an async entry, because it hands the thread back and resumes the guest
  later. That is time slicing many guests on one thread, which is probably where
  "interrupts need async" comes from.

Historically, Mach 3.0's continuation-based kernel (Draves et al., SOSP 1991)
dropped per-thread kernel stacks to save memory, and Fluke (Ford et al., OSDI
1999) built both kernel models from one source and found them orthogonal to the
API's semantics. Continuations are a resource optimization, not a condition of
interruptibility.

Async also creates one constraint here rather than removing one. The kill kick
must not interrupt a store while its task is inside a syscall, because "an
interrupt cancels the host futures the store has suspended", which a task inside
a syscall would lose mid-flight
([Force kill](architecture/execution.md#force-kill)). Once no syscall leaves a
future with the engine (stage 2), the kick can interrupt at any time: the engine
never preempts a running import and checks the interrupt when the import
returns.

### What async does here today

**Native.** Every guest thread already has an OS thread of its own, which
drives the guest with `block_on`
([`tokio_host.rs:147`](../wlk/crates/host/src/tokio_host.rs:147)). Suspension
frees no thread. It is load-bearing only in these places:

| Mechanism | Where | Needs |
| --- | --- | --- |
| WASIX contexts (`context_create`, `context_switch`) | [`contexts.rs`](../lib/wasix/exec/src/contexts.rs:1): each context is a call of its own on a shared store; `switch` stays pending until the context is active again | Several guest stacks on one thread: real suspension |
| Tasks that share a guest's host thread | The initial process of `Machine::run_module`, which runs on its caller's executor ([`run_image`](../lib/wasix/runtime/src/lib.rs:1341)); a usermode helper that is not dedicated ([`lib.rs:1908`](../lib/wasix/runtime/src/lib.rs:1908)); the timer driver's and console pump's fallbacks ([`timer.rs:318`](../wlk/crates/kernel/src/timer.rs:318), [`console.rs:143`](../wlk/crates/kernel/src/tty/console.rs:143)); cleanup queued with `spawn_local` ([`loader.rs:337`](../wlk/crates/kernel/src/loader.rs:337), [`loader_cleanup.rs:464`](../wlk/crates/host/src/loader_cleanup.rs:464) and [`:971`](../wlk/crates/host/src/loader_cleanup.rs:971), [`dylink/src/runtime/mod.rs:566`](../lib/wasix/dylink/src/runtime/mod.rs:566)); `GuestRuntime::Own`, whose I/O driver runs only while the guest's thread polls it ([`tokio_host.rs:164`](../wlk/crates/host/src/tokio_host.rs:164)) | A blocked guest starves them, or deadlocks with them: a reservation's release takes `mm.op`, so one that starts and waits blocks the next `mmap` on that thread |
| Cancellation by dropping the guest's future | [`cancellation.rs:255`](../lib/wasix/exec/src/cancellation.rs:255) (abandoning the outer waiter); [`process.rs:1061`](../lib/wasix/exec/src/process.rs:1061) (`killable` loader work); extension imports, whose future a kill drops ([Extension waits](architecture/execution.md#extension-waits)) | A kill and a wake instead, once imports are synchronous |
| Cooperative loader work for a traced task | [`cooperative.rs`](../lib/wasix/exec/src/cooperative.rs:63): while a traced task's syscall stays pending (a ptrace stop), a peer thread's `dlopen` round runs on its instance with the store taken from outside the call (gated by `loader_cooperative_safe`, [`loader.rs:230`](../wlk/crates/kernel/src/loader.rs:230)) | The guest suspended. A blocked thread would hold the peer's `dlopen` until the tracer resumes the task |

Signal handlers (nested guest calls), `siglongjmp` across host frames (an
exception the import throws), vfork, asyncify's levels, job-control stops and
`Machine::shutdown` need only wakeable waits and nested synchronous calls. A
`CLONE_VM | CLONE_VFORK` child runs on its parent's stack as a task switch, and
the parent comes back by a `longjmp` through `wasixv2_vfork_return`; an asyncify
fork with `CLONE_VFORK` and no `CLONE_VM` waits in
[`vfork_returned`](../lib/wasix/exec/src/fork.rs:186) for a child on another
thread. Asyncify unwinds into linear memory and its import returns. A
job-control stop already returns for loader work (`stop_wait`,
`wlk/crates/kernel/src/signal.rs`).

**Browser.** Guests run on workers, never on the page. A worker parked in
`Atomics.wait` cannot service its own Promises or timers
([browser.md](architecture/browser.md#worker-model)).
Most completions already come from elsewhere: the timer worker, the I/O worker
(`fetch`, WebSockets), the main thread (Node sockets), the memory-copy worker.
Three things belong to the guest's own worker and need its event loop to run
while the guest waits: the WebGPU device, the N-API host-JavaScript realm
(Edge.js in the browser, `lib/napi/src/guest/napi_js.rs`), and GUI waits. That
is a yield to the event loop, not an interrupt, and it is exactly what JSPI
cannot do under a JavaScript frame. Both programs already have the shape this
needs: Edge.js has one provider checkpoint per event-loop turn (JSPI on the
host-JavaScript provider, a synchronous drain elsewhere), and Nauta's idle GUI
wait suspends through JSPI or blocks (`&guiwait=sync`).

## Design

### The rule

A syscall import never suspends its guest. If the syscall cannot finish at once,
the import parks its host thread and polls again each time the syscall's waker
fires. A signal, a kill, task work or a stop reaches the wait the way it does
today: the kernel wakes the waiter, the syscall returns, and the return-to-guest
path ([`complete`](../lib/wasix/exec/src/lib.rs:1604)) handles it.

Three host-thread rules follow, and are enforced, not documented only:

1. A guest's host thread runs nothing else: no `spawn_local` onto it, and no
   I/O reactor that only that thread drives.
2. Whatever wakes a blocked guest runs on another thread: tokio's workers, the
   blocking pool, the native timer thread, the SDK's services thread, the
   browser's timer and I/O workers.
3. A host lock a guest can wait on is never handed to a queued waiter whose
   thread cannot run (the lesson of #171's in-memory workspace).

### Which imports still suspend

| Imports | Policy | Why |
| --- | --- | --- |
| Every syscall, wasixv2 and v1 | Block | The rule above |
| `context_create`, `context_switch` | Suspend (as today: `sys` and a shared store only) | Several guest stacks on one thread |
| Browser event-loop checkpoints: N-API host-JavaScript checkpoint, GUI suspending waits, WebGPU waits; the extensions' `system_yield` | Suspend where the stack allows it, block otherwise | The guest's worker must run its own event loop; when it cannot (a re-entered guest), block with a bounded wait as Nauta's `&guiwait=sync` does |

### Stage 1: block instead of suspend

**Engine.** No change. An import made with `Function::new_typed_async` from a
function that returns a `Deferred` runs inside the call, with the store in
reach, and costs what a synchronous import costs when it returns
`Deferred::ready`. A syscall import is such a function: it runs the generated
shim's future to its end with `wlk_host::block_on`, which parks the thread while
the future is pending and polls it again when its waker fires, and returns
`Deferred::ready`. Nothing suspends, so a guest re-entered through `Function::call`
blocks rather than traps. A kill needs no engine interrupt here: the kernel wakes
the wait of a task in a syscall, and the return to the guest takes the kill
([Force kill](architecture/execution.md#force-kill)). `block_on` polls outside
tokio's cooperative budget, since a parked thread never yields to tokio (a
budget-exhausted resource returns `Pending` until it does). Engine #171's
process-wide switch is not needed. Its blocked-thread warning (30 s) is not
carried over yet.

In a browser this holds only where JSPI is: the engine's JavaScript backend
makes an async import only with JSPI (an assert in `new_async_boxed`, still on
engine `main` at `c667b569`), and exec enters every guest through `call_async`,
which is JSPI's `WebAssembly.promising`. Running guests on a worker without
JSPI needs an engine that makes async imports without it (a pending future
then fails, as for a guest entered synchronously) and a synchronous guest entry
in exec. That part of step 4 below is not stage 1 work without an engine
change.

**Product.**

1. Syscall imports take the block policy:
   - the generated wasixv2 imports, through the `Function::new_typed_async`
     line in [`codegen/src/exec.rs:113`](../lib/wasix/codegen/src/exec.rs:113)
     and `exit_group`'s at
     [`:269`](../lib/wasix/codegen/src/exec.rs:269). Line 113 also emits
     `context_create` and `context_switch`, which keep suspending;
   - exec's hand-written imports: `clone`/`clone3`, `stack_save` and
     `stack_restore` ([`fork.rs`](../lib/wasix/exec/src/fork.rs:62));
   - every v1 shim (`ShimFunction`, `lib/wasix/v1-adapter/src/imports.rs:781`),
     except v1's `context_create` and `context_switch`;
   - the extension's `system_yield`
     ([`instantiation.rs:137`](../lib/wasix/exec/src/instantiation.rs:137)),
     which is `sched_yield`.

   One adapter does this: `lib/wasix/exec/src/syscall_import.rs` for the
   wasixv2 shims, the same few lines in v1's `ShimFunction`. The v1 startup
   function at `lib/wasix/v1-adapter/src/instance.rs:212` stays async: only the
   host calls it, through `call_async`. The browser checkpoints are part of the
   browser step.
2. Apply the host-thread rules:
   - the initial process of `run_module` runs alone on its caller's thread, or
     exec moves it to one ([decision 3](#decisions-for-the-owner));
   - a usermode helper always gets a thread of its own;
   - the kernel's timer driver and console pump fail instead of falling back to
     `spawn_local`, as the timer driver already does in the browser;
   - the cleanup that `spawn_local` queues (a reservation's release in
     `wlk/crates/kernel/src/loader.rs`, `wlk/crates/host/src/loader_cleanup.rs`,
     dylink's jobs) goes to a service thread;
   - a guest thread never owns its reactor: `GuestRuntime::Own` takes a
     runtime whose driver runs on a thread of its own;
   - a future driven inside a tokio task is polled outside tokio's cooperative
     budget, as napi's `run_to_completion` already does
     (`lib/napi/src/guest/drive.rs`).
3. Loader work for a traced task in a ptrace stop runs inside the import. Today
   [`cooperative.rs`](../lib/wasix/exec/src/cooperative.rs:63) races the guest's
   future against the loader gate, and runs a peer's `dlopen` work while the
   syscall future is pending in a syscall-entry or syscall-exit stop. A blocked
   import's future is never pending at that level, so the blocking import runs
   the same race around the syscall's future and the work through the ABI's
   `loader_work`, with its own reach of the store. The stop, the tracer and the
   kernel see no change.
4. Browser: guests run on the blocking profile (`BrowserExecutor::new`).
   `browser::spawn` and `Abis::configure_store`
   ([`abi.rs:594`](../lib/wasix/exec/src/abi.rs:594)) stop refusing a worker
   without JSPI. Completions move off the guest's worker: the JS SDK's `fetch`
   (`lib/sdk/js/bindings/src/http_client.rs`) goes through the I/O worker, and
   provider file systems through the existing synchronous bridge. JSPI becomes
   optional, needed only for the checkpoints' latency. Done so far: syscalls
   block on the facade's workers, which keep JSPI
   ([what was built](#stage-1-in-the-browser-what-was-built)); the blocking
   profile and the JS SDK need the engine change above and their own work.
5. #171's per-wait `set_thread_blocking` is removed, since the import blocks
   every wait; its 30 s warning moves to the engine's blocking loop. Kept from
   #171: the in-memory workspace that answers inline. Kept from #183: the native
   SDK's opt-in in its services and its tests. Its kick of a killed task is
   superseded: `main` already kicks killed tasks and ends their
   `memory.atomic.wait` (#169, [Force kill](architecture/execution.md#force-kill)).
   Done, with one difference: `set_thread_blocking` stays, as the JS SDK's say
   at the import rather than per wait, because the browser step blocks only on
   the facade's workers ([Folding #171 and #183](#folding-171-and-183)).

The kernel changes only where it falls back to `spawn_local` and in the ptrace
stop. The `Syscalls` trait, the guest ABI and libc do not change, so this is not
an ABI change.

**Tests.** Next to #183's tests in
[`runtime/tests/machine.rs`](../lib/wasix/runtime/tests/machine.rs) and the
custom binding tests in
[`custom_bindings.rs`](../lib/wasix/runtime/tests/custom_bindings.rs): a WAT
guest whose host import calls back into the guest, which then waits in each of
`futex`, `ppoll`, `epoll_pwait`, `nanosleep`, a pipe read, `wait4` and a provider
file system's `stat`. Each must

- finish once another thread completes the wait;
- take a signal: `EINTR`, or a restart with `SA_RESTART`;
- end on a kill, with the signal's status.

The same cases run in the browser on the blocking profile
([browser-testing.md](workflows/browser-testing.md)). Then the existing gates:
the wlk workspace, `make test-wasix1`, the WASIX suite, the SDK suites, Edge.js
on N-API and a Nauta browser smoke.

### Stage 1 on native: what was built

- `wlk_host::block_on` (`wlk/crates/host/src/block.rs`) runs a future to its
  end on the calling thread, parking it while the future is pending, outside
  tokio's cooperative budget. Each call has its own wake flag, so a nested
  call (a signal handler's syscall) does not take the outer call's wake. A
  future that wakes itself (the kernel's `sched_yield`) yields the host thread
  before its next poll, as `sched_yield` does on Linux.
- Syscall imports run as `Deferred` imports that block
  (`lib/wasix/exec/src/syscall_import.rs`): the generated wasixv2 imports
  (codegen and `generated.rs`), `clone`/`clone3`, `stack_save`,
  `stack_restore`, the extensions' `system_yield`, and every v1 shim but
  `context_create` and `context_switch`. In a browser they block where the
  worker can ([below](#stage-1-in-the-browser-what-was-built)) and suspend
  elsewhere.
- Loader work for a traced task in a ptrace stop runs inside the blocking
  import (`cooperative::import`, through the ABI's `loader_work`).
- `Machine::run_module` and `Machine::run_file` run the first image on a host
  thread of their own (`lib/wasix/runtime/src/own_thread.rs`). A host that
  starts no threads runs it on the caller's thread. An owning-thread hook
  already starts its own worker for either entry point. Dropping the waiter
  sends SIGKILL. The worker retains the task until it finishes, and shutdown
  drains detached runs.
- On a blocking host the core dump helper runs on a separate thread so it
  can drain the pipe. Fatal signals interrupt a blocked dump, host output,
  and mounted provider callbacks. The kernel finishes the syscall so an
  interrupted msync returns its mappings and releases the mm lock.
- Outside a multi-thread runtime, TokioHost shares a pool of two to four
  workers for I/O and timers. Each guest thread drains its LocalSet after
  the guest returns, including loader and reservation cleanup.
- Tests: `lib/wasix/runtime/tests/reentry.rs` re-enters a guest through a
  synchronous host import; the guest then sleeps, reads what another thread
  writes, and takes `SIGTERM` and `SIGKILL` in `ppoll`. All exit with status
  139 (the trap) when the imports suspend. `runtime/tests/cooperative.rs` now
  runs its traced guest on a thread of its own, with the test as its tracer.
  Three tests that were ignored because a kill sent from the guest's own
  executor never ran now pass and are no longer ignored
  (`shutdown_ends_a_busy_guest_on_the_same_executor`,
  `shutdown_ends_a_guest_blocked_in_an_atomic_wait_after_ready_calls`, and v1's
  `shutdown_ends_a_v1_ready_call_loop`). `sched_yield_lets_a_sibling_task_run`
  was removed: the guest no longer shares the caller's thread, and the busy
  guest test shows the caller's tasks run. Re-entry tests also exercise
  futex and epoll timeouts, waitid, and a signal interrupting or restarting a read.
  The SDK tests a kill during a pending provider read.
- **Cancellation kills** (stage 2's step 3, brought forward). With syscalls
  that block, a native guest's future is pending only while it suspends
  (contexts, extension imports), so a cancellation can rarely drop it. A
  `Cancellation` (`cancellation.rs`: an exec takeover, an abandoned
  committed-entry waiter, a spawn's startup) now also kills the task's thread
  group (`Control::fault` with `SIGKILL`) when the request comes while `run` is
  inside the guest's poll and the run owns the task. The kill ends the wait,
  and the guest ends as a killed one does. A request between polls drops the
  guest as before and kills nothing. Unit tests:
  `cancellation::kill_tests`.
- A fatal signal interrupts the parent's wait for file actions during
  `proc_spawn2`. The failed spawn reaps the child before returning
  (`spawn_cancellation::a_parent_killed_in_its_childs_file_actions_reaps_the_exact_child`).
  `resolve_pending_signals_run_canonical_actions_before_host_admission` now
  runs its guest on a thread of its own.
- Left for later: the GUI, WebGPU and media extensions' own async imports,
  and imports called by a start function (they run before the task is bound,
  as before). #171 and #183 are folded
  ([Folding #171 and #183](#folding-171-and-183)); their 30 s warning applies
  only to a browser thread that blocks on the embedder's say, not to native
  threads. The browser is below.

### Stage 1 in the browser: what was built

The owner chose on 2026-12-11 to do the browser facade first, without the
engine change that running guests without JSPI needs (see
[Stage 1](#stage-1-block-instead-of-suspend)).

- `wlk_host::can_block` (`wlk/crates/host/src/block.rs`) tells whether the
  calling thread can wait in `block_on`: always on native; in a browser only on
  a worker that a `BrowserExecutor` drives, on either profile (feature
  `browser`). There `wlk_host::block_on` is `wlk_host::browser::block_on`,
  which parks the worker in `Atomics.wait` on its scheduler word and goes on
  polling the worker's own tasks.
- The syscall imports (`syscall_import.rs`, v1's `ShimFunction`) check
  `can_block` at each call: where it holds they block, as on native; elsewhere
  (the JS SDK's pool, `WebHost`'s single event loop) they return
  `Deferred::pending` and suspend the guest through JSPI as before, unless the
  embedder says the thread may block (the JS SDK does for a guest that cannot
  suspend; see [Folding #171 and #183](#folding-171-and-183)). Native's
  code path is the same; `can_block` is a constant there.
- Guests still run on the JSPI profile only: `browser::spawn` and
  `Abis::configure_store` keep refusing a worker without JSPI.
- What a facade syscall waits for already completes on other workers (timer
  worker, I/O worker, service workers, memory copy); the in-memory provider
  answers inline. Nothing in the facade's syscall paths awaits a JavaScript
  promise on the guest's worker.
- Test: `reentry_smoke_jspi` in the facade example
  (`lib/wasix/runtime/examples/browser/reentry.rs`), run by `lifecycle.mjs`
  with `JSPI=1`. A synchronous host import re-enters the guest, which then
  sleeps (status 0), and waits in `ppoll` for `SIGTERM` (143) and a kill (137).
  Chrome 158 on macOS passed it four times out of four. With `can_block`
  forced false all three end with 139, the trap.
- Not done: the JS SDK beyond guests that cannot suspend: its `fetch`
  (`http_client.rs`) and `spawn_local` run on the guest's own worker, so
  blocking every wait there could deadlock; running
  guests without JSPI (engine and exec entry); Firefox and WebKit; the guest
  fixture runner, whose fixtures need the no-JSPI profile.

### Folding #171 and #183

Folded into `feat/sync-syscalls-stage1` on 2026-12-11.

- **Already on `main`:** #171's engine moves (`guest_cannot_suspend`, the
  memory and table type accessors) and its submodule moves.
- **Kept from #171, the in-memory workspace answers inline** (its commits 2
  and 6, applied as they were): `FileSystem::answers_inline`, sealed to the
  SDK and true only for its `Directory`; `ProviderRuntime::call_inline` and
  `open_inline` (`wasix` only); `GuestFs` runs that provider's calls where the
  guest makes them and takes its namespace and directory-listing locks
  without queueing, so a lock is never handed to a waiter whose worker is
  blocked under it. Test: `the_in_memory_directory_answers_at_the_first_poll`.
- **Kept from #171, the embedder's say:** `wlk_host::set_thread_blocking(probe,
  warn)` and `BLOCKING_WARNING` (`wlk/crates/host/src/block.rs`). The probe now
  feeds `can_block` at the syscall import, so it covers every syscall, not
  only futex waits. The JS SDK registers #171's probe at start (a worker, and
  `wasmer::js::guest_cannot_suspend()`): a guest that can suspend still
  suspends, since the JS SDK's `fetch` and local tasks run on the guest's
  worker. The 30 s warning is in `block_on`, only for a thread that blocks on
  the embedder's say, and counted in parks that time out, since a browser
  thread may have no clock.
- **Dropped from #171:** the kernel's per-wait blocking (futex waits, PI futex
  waits, requeue-PI sleeps, the PI table lock), its deadline bookkeeping in the
  blocking loop (the JS SDK's timers already fire on a timer worker of their
  own, and the kernel's timeouts wake the blocked thread from there), and
  its special case for `sched_yield`, which `block_on` already returns at its
  second poll, after `yield_now` (a no-op on wasm32).
- **From #183:** the native SDK's call to
  `wasmer::sys::block_guests_that_cannot_suspend` is not needed, since every
  native syscall import blocks, and the engine does not have it (wasmer-engine
  #171 is not merged). Its kick is on `main` (#169), and `execution.md`'s
  [Force kill](architecture/execution.md#force-kill) covers what its doc
  sections said. Kept: `exit_group_ends_a_thread_blocked_in_an_atomic_wait`
  (`lib/wasix/runtime/tests/machine.rs`), which passes here and times out
  with `WorkFlag::kick` disabled.
- Checked on this Mac: `wasmer-sdk`, `wasix-runtime` and `wasix-exec` 562 of
  562; `wlk-host` 27 of 27 and its clippy (native, `browser`, `web`); the JS
  SDK's wasm32 build and clippy, and its Node groups, which match the
  baseline (`terminal-resize`, `worker-failure`, `multi-worker` and
  `guest-memory` failed before any change); `make check-wasixv2-wasm`; the
  facade lifecycle in Chrome 158, re-entry included.
- Not done: closing #171, #183 and wasmer-engine #171; a Nauta run on the JS
  SDK; a JS SDK test of a re-entered guest's syscall (the bindings' Rust tests
  run only under a runner with no `Worker`, where the probe is false).

### Stage 2: synchronous imports

Stage 2 changes how the code is written and what it costs, not what guests see.

1. **Imports.** Codegen emits `Function::new_typed` shims. A shim builds the
   syscall's `MaybeFuture`; `Ready` returns at once (#105's fast path), and a
   `Future` goes to one exec function that polls it with a thread-unparking
   waker, outside tokio's budget, and parks between polls.
   `return_to_guest` becomes synchronous: it runs task work the same way and
   calls signal handlers with `Function::call`. `ImportEnv` and `AsyncEnv` give
   way to `FunctionEnvMut`, so `GuestMemory` reads and writes without slices.
2. **Exec's drivers.** `call_guest`, the asyncify levels, vfork returns and
   signal handlers become synchronous calls on the guest's thread.
   `Machine::run` stays async for embedders: it awaits the guest thread's end.
3. **Cancellation.** Abandoning a run's waiter kills the thread group and waits
   for it, instead of dropping the guest's future (`cancellation.rs`); stage 1
   already kills when the guest is inside its poll, and the drop goes away.
   `killable` loader work waits for the work or the kill, and the import then
   unwinds. An extension import's blocking wait returns on `pending_work`, which
   a kill raises, and `InstanceContext::system_yield`
   ([`lib/extension/src/lib.rs`](../lib/extension/src/lib.rs:94)) becomes a
   synchronous function. That is a change to the GUI, WebGPU and media
   submodules, each in its own repository.
4. **Cooperative loader work** is gone: stage 1 already runs a peer's `dlopen`
   round from the return-to-guest path of every wait, the ptrace stop included,
   so `cooperative.rs` and its `drive` go away.
5. **The kick** interrupts the store whenever the task is killed. The marks of
   running guest code in `ExecEnv::enter` and `complete` go away. The window in
   which the engine drops an interrupt of a store with no call installed stays,
   and so does the CPU sampler's retry
   ([execution.md](architecture/execution.md#force-kill)).
6. **Contexts** either use a synchronous stack-switching API from the engine
   (the primitives exist on `sys`: `wasmer_call_trampoline_suspendable`,
   `SuspendedCall::resume`, `suspend_wasm_call`) or stay the one async import
   family, entered with `call_async` only by guests that use them
   ([decision 5](#decisions-for-the-owner)).

**Measure** with [`runtime/benches/syscalls.rs`](../lib/wasix/runtime/benches/syscalls.rs)
before and after (`cargo bench -p wasix-runtime --bench syscalls`). Reference
points: a ready v2 syscall costs about 220 ns end to end after #105, mostly CPU
accounting clock reads; in the engine alone a synchronous import costs about
3.3 ns and an async import that is ready at once 12 to 15 ns (engine
`benches/async_import.rs`). The gain is real but not the reason for the change;
correctness under re-entry is.

### Engine track: a resumable interrupt

The engine's interrupt only kills: a poll faults on a protected page and the
guest's stack is discarded. So a busy guest takes no signal, stop, asynchronous
`pthread_cancel` or timeout until its next syscall
([Busy guests](architecture/execution.md#busy-guests)): CPython's
`while True: pass` never raises `KeyboardInterrupt`, `SIGSTOP` does not stop a
computing process, and Go's `SIGURG` preemption does not preempt a tight loop.
This holds with async syscalls too.

What the engine would need, as Wasmtime's `Continue` does it:

1. The poll becomes a check with a cold call to a VM builtin, instead of a fault.
   That costs a compare and a branch per loop header more than today's load.
2. The builtin switches to the host stack and calls a store hook that answers
   continue or trap (or yield, where the call is suspendable).
3. Acknowledging an interrupt clears it, separately from a kill, which stays
   sticky and refuses new entries.
4. The product adds a return-to-guest path with no restart slot. A signal
   handler runs as a nested call, and a stop blocks the thread.

Nothing in the module changes, so this fits
[modules run as built](architecture/execution.md#modules-run-as-built). It is
independent of stages 1 and 2, and easier after them, because a hook that may
block the thread fits a world where blocking is the rule.

## What does not change

- The kernel's syscalls and wait queues, the `Syscalls` and `Control` traits and
  `MaybeFuture`. The kernel changes only in its `spawn_local` fallbacks and the
  ptrace stop (stage 1).
- `wlk-native`, whose supervisor drives pending calls as local futures on one
  thread ([native-runner.md](architecture/native-runner.md)).
- The guest ABI, libc2 and the asyncify configuration's guest-side unwinding.
- `memory.atomic.wait`: it still waits in the engine's own queue, which a kill
  ends and a signal does not ([Atomic waits](architecture/execution.md#atomic-waits)).

## Costs and risks

- **One host thread per guest thread.** Native already pays it, and browser
  guest threads already get a worker each. What is lost is the option of parking
  many idle guests on few threads; nothing uses it today.
- **Deadlock when the wake needs the blocked thread.** The host-thread rules
  exist for this. Stage 1 should add a debug assertion that a guest's host
  thread is not asked to run anything else while its guest waits.
- **Every wait needs a wake path.** Kernel waits have one by construction. Host
  futures outside the kernel (extensions, providers, the loader) are the ones to
  audit: the original Wasmer's socket reads ignored signals because their
  blocking path had no signal poller.
- **The 30 s warning** from #171 stays, as the first sign of a missed wake.
- **`WebHost`** (one JavaScript event loop, no guest threads) cannot block, yet
  runs single-threaded guests through `run_module` (the v1 adapter's HTTP tests,
  `lib/wasix/v1-adapter/tests/http.rs`). Its stores say they may not block, so
  its guests keep suspending through JSPI and keep today's limits under
  re-entry.
- **A parked tokio worker.** An embedder that awaits `Machine::run_module`
  inside `tokio::spawn` gives the guest a tokio worker thread, which a blocked
  syscall parks. A multi-thread runtime survives it; a current-thread runtime
  stalls everything else on it ([decision 3](#decisions-for-the-owner)).

## Decisions for the owner

1. **Two stages, or straight to synchronous imports.** Recommended: two. Stage 1
   fixes Nauta and Edge.js with little code and keeps today's cancellation;
   stage 2 is cost and cleanup, and can land in pieces.
2. **The engine's API.** Recommended: a policy per async import (block, suspend,
   or suspend when possible), over a store-wide or process-wide switch.
   Contexts and the browser checkpoints need the other two.
3. **Where the initial process of `run_module` runs.** Keep it on its caller's
   thread, with the host-thread rules checked, or always on a thread of its own.
   On the caller's thread a blocked syscall parks whatever runs the caller: a
   tokio worker, or a whole current-thread runtime. The CLI drives WASIX on its
   main thread, and on Windows links that thread with an 8 MiB stack for it.
   Recommended: a thread of its own unless the caller says it owns its thread
   (the way `spawn_program` already chooses between `spawn_thread` and
   `run_on_owning_thread`).
4. **JSPI in the browser.** Recommended: guests run on the blocking profile,
   and JSPI is optional, used only by the event-loop checkpoints. Found while
   building stage 1: this needs the engine to make async imports without JSPI
   and exec to enter guests synchronously. The owner chose on 2026-12-11 to do
   the facade first: syscalls block on its runtime workers, which keep JSPI.
5. **Contexts in stage 2.** A synchronous stack-switching API in the engine, or
   contexts stay async and their guests are entered with `call_async`.
   Recommended: the engine API, since contexts are `sys`-only today anyway.
6. **The resumable interrupt.** Schedule it now as its own engine project, or
   after stage 2. Recommended: now, in parallel; it is the only part of this
   that gives users something they do not have with either model.
7. **The open pull requests.** Recommended: fold them into stage 1 and close
   them. From wasmer-next #171, keep the inline workspace and the 30 s warning
   (moved to the engine), and drop the per-wait `set_thread_blocking`. From
   #183, keep the native SDK's opt-in and its tests; its kick is already on
   `main` (#169). wasmer-engine #171 becomes the block policy. Folded on
   2026-12-11 at the owner's word; the pull requests are not closed yet.
