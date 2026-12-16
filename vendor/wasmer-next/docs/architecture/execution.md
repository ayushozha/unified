# Execution

The execution layer runs WebAssembly images for kernel tasks and hands guest control flow
back to the kernel. It is the only part of the WASIX stack below the facade that knows the
Wasm engine: the kernel (`wlk/crates/kernel`) is engine-free and is driven through the
`Syscalls` and `Control` traits of `wlk/crates/syscalls`.

| Crate | Path | Role |
| --- | --- | --- |
| `wasix-exec` | `lib/wasix/exec` | Instances, ABIs, suspension, the return-to-guest path, signal frames, threads, `execve`, fork and vfork, function tables, guest memory |
| `wasix-load` | `lib/wasix/load` | `ModuleLoader`: image identity, cache keys, the module cache and compilation |
| `wasix-dylink` | `lib/wasix/dylink` | Side-module loading and linking, closures |
| `wasmer-asyncify` | `lib/asyncify` | Engine-level asyncify driver: a module's `asyncify_*` exports and the unwind/rewind call loop |
| `wasix-v1-adapter` | `lib/wasix/v1-adapter` | The WASIX v1 ABI, a second ABI of this layer ([wasix1-adapter.md](wasix1-adapter.md)) |
| `wasix-runtime` | `lib/wasix/runtime` | The facade (`Machine`, `MachineBuilder`) that assembles kernel, exec and drivers |

In this document "exec" means the `wasix-exec` crate and `execve` the syscall. Exec drives
any `Syscalls` implementation through the return-to-guest interface and never reaches into
kernel internals. Its import shims (`lib/wasix/exec/src/generated.rs`) are
generated from the canonical WIT; see [abi-and-codegen.md](abi-and-codegen.md).

## Loading

### Executable formats

The kernel resolves an `execve` path and checks permissions; the execution layer only
interprets bytes. The split mirrors Linux's binary format handlers (`fs/exec.c`,
`search_binary_handler`):

1. The kernel reads the file's first 256 bytes (`BINPRM_BUF_SIZE`) and asks its `Binfmt`, which
   exec's `Abis` (installed by the facade) implements, whether they start an image. That is the
   loader's `probe` (`lib/wasix/exec/src/loader.rs`), by default Wasm's magic and version 1.
2. Only then does it read the whole file and ask again (`Binfmt::check`): does some ABI
   serve the image's imports (`Abi::matches_image`, from the import section).
3. Anything else (a module importing no ABI, a `wasix_64v1` module, a component, a
   truncated module) fails `execve` with `ENOEXEC`, and the caller keeps its image.

Past the point of no return, a module that passed both checks but does not compile or
instantiate kills the process with `SIGSEGV`, as a corrupt ELF does past
`begin_new_exec`. The first program of a run fails differently: `Machine::run_file` starts a
process by having it `execve` a guest path, so it gets everything `execve` does (scripts,
set-id bits, `/proc/self/exe`), but a failure to compile or instantiate is returned to the
embedder, as `Machine::run_module` does for an already compiled module.

Before an image is a Wasm module it may be:

- **A `#!` script**, handled as `fs/binfmt_script.c` does: the first 256 bytes NUL-padded, a
  truncated interpreter path is `ENOEXEC`, only spaces and tabs separate, at most one
  argument. Five rewrites are allowed and a sixth is `ELOOP`; a script named through a
  close-on-exec descriptor is `ENOENT`.
- **A `binfmt_misc` format** (`wlk/crates/kernel/src/binfmt_misc.rs`), tried before `#!` as
  on Linux, with the `P`, `F`, `O`, `C` and `T` flags. `L` opens and drops the program
  interpreter (Wasm images have none); `B` is `EINVAL`. Each user namespace that mounts the
  filesystem gets its own registry, as in Linux 6.7.
- **A virtual command**: an embedder-registered host command. Registered commands are
  executable regular files in a read-only command filesystem, the topmost lower layer of the
  root. `execve` checks the resolved file as usual and recognizes the command by open-file
  identity. The host future runs in the same task after the exec commits, without a Wasm
  instance, so filesystem visibility, permissions, namespaces, signals and wait status stay
  those of the task.

The image reaches exec as an `Image`: the file's bytes, shared rather than copied when the
filesystem keeps them unchanging in memory (package volumes and commands), plus its
content hash.

`execve`'s commit follows `de_thread`: the other threads are killed and the caller waits,
killable, until they are gone and the leader's instance has left the old image. Only then do
futexes go to their waiters, the old memory end, and credentials, descriptors, dispositions and
arguments change. A group already exiting, or in another `execve`, fails it with `EAGAIN`. From
a thread other than the leader, the new image runs in the leader's instance with the caller's
signal state (Linux's pid exchange) and the caller exits; a `clone` during the commit fails
with `EINTR`. Dynamic-link preparation of the new image runs after the commit
(`lib/wasix/exec/src/preparation.rs`), so its failures use the new-image failure path and never
resume the old executable.

### The module loader

One loader, `wasix_load::ModuleLoader` (`lib/wasix/load/src/lib.rs`, which implements
exec's `Loader` trait), turns every process
image and side module into a compiled module, for the facade's default loader,
`wasmer run` and the SDK alike.

- **Identity.** An image's identity is its `ContentHash`: the one its package records
  (trusted), or SHA-256 computed once and kept with the file's contents.
- **Cache key.** The loader composes the key from that hash, the request's `Kind` (`Main`,
  `Side { layout }` or `Raw`), the compiler's version (`Compiler::version`) and the engine's
  settings (target, CPU features, Wasm features), and goes through one `ModuleCache`
  (`wasmer_module_cache::Layered`: memory, then artifact stores).
- **Compilation.** On a miss it calls its `Compiler`, which compiles the bytes as they are.
  An `EngineSelect` picks the engine: the CLI by backend and module features, the SDK per
  feature set. A custom compiler must change its version whenever it makes different code
  from the same bytes, or a cache serves stale artifacts.
- **No state of its own.** Memory entries are per engine instance, and compile single-flight
  belongs to the compiler (`CompileFlights`).

A load returns the engine and the module, nothing else. Dylink reads a dynamically linked
main's metadata from the compiled module, so a main read back from an artifact
(`wasmer compile`) starts like one just compiled. Browser (`js`) builds use exec's uncached
`Compile` loader.

### Modules run as built

No module is rewritten before it compiles, a dynamically linked one included.
Interrupting a busy guest is the engine's job and blocking is libc's (through
syscalls), as on a native OS, so the runtime instruments nothing. A module that
compiles from its own bytes also keeps the cache key simple and lets a browser
stream-compile `wasixcc` output. The cost is the set of
[current limitations](#current-limitations-of-interruption) below.

Concerns that a load-time rewrite could address, and how the execution layer handles them
instead:

| Concern | How it is handled |
| --- | --- |
| Interrupting a busy guest | The engine's interrupt ends a killed task's guest code ([Force kill](#force-kill)); other signals arrive at syscalls ([Interruption](#interruption-and-preemption)) |
| `memory.atomic.wait` and `notify` | libc waits through `SYS_futex`; the instruction waits in the engine's own queue |
| `memory.grow` | An imported memory is created with the ABI's maximum (`Abi::memory_limit`, `import_memory` in `lib/wasix/exec/src/lib.rs`) |
| Trap kinds | The engine's trap code on native backends |
| The start function | The engine runs it at instantiation |
| Finding the function table | The module's own table export ([Function tables](#function-tables)) |

### Start functions

The engine runs a module's Wasm start function whenever it instantiates the module: for a
process, for each of its threads, and for a fork child before its parent's memory image
replaces the child's memory. Start therefore runs before the instance's memory, ABI and
hook attachments are bound. wasm-ld's start function for a shared memory
(`__wasm_init_memory`) calls no import: it initializes memory once, guarded by a flag in the
module's data, and is a no-op in later instances. A start trap is an instantiation failure.

#### Start functions that call imports

An import called from a start function sees no bound memory or ABI, and cannot wait the
way a syscall from `_start` can: the task it would wait as is not bound yet. Modules built by `wasixcc`
do not do this. `killed_start_blocked_in_a_syscall_reports_the_signal_status`
(`lib/wasix/runtime/tests/custom_bindings.rs`) is ignored for this reason, with no feature that
turns it on.

## ABIs

An `Abi` (`lib/wasix/exec/src/abi.rs`) is what makes a module a guest of the kernel: which
imports an instance gets, how it is bound, how the engine enters it, starts its threads,
delivers signals to it and resumes a vfork parent, and how far its memory may grow. Its
per-instance half is an `AbiInstance`, which also answers function-table and dynamic-loader
requests.

`Abis` is the ordered registry that process images, `execve`d images and vfork children
select from, so a v1 program may `execve` a v2 one and the other way round:

1. `Wasixv2` (`lib/wasix/exec/src/wasixv2.rs`), the native ABI: the generated import
   table, `_start`, `wasixv2_thread_start`, the riscv32-shaped signal frame and the
   `wasixv2_vfork_return` export.
2. `Wasix1`, added by the facade's `wasix1` feature (on by default); see
   [wasix1-adapter.md](wasix1-adapter.md).
3. `PlainCommand` (`lib/wasix/exec/src/plain.rs`), a fallback for commands whose imports
   the registered instantiation hooks provide entirely.

Instantiation hooks (`wasix_exec::InstantiationHook`) and instance extensions run on every
instance the layer creates, independent of the selected ABI: main images, threads,
`execve`d images and side modules. See [extensions.md](extensions.md).

## Tasks, instances and threads

- A process image is one instance, in a `Store` of its own.
- A thread created with a shared address space is another instance of the image's module
  on the same shared memory, in its own `Store` (`lib/wasix/exec/src/thread.rs`). The
  kernel creates the task in `thread-spawn`, which takes `clone3`'s `struct clone_args`
  (parsed by the same code) and a `thread-start` record, and asks for the start on the
  return-to-guest path (`GuestAction::StartThread`, with a `ThreadStart`). Before the entry
  runs, exec sets the new instance's `__stack_pointer` to the top of the stack in
  `clone_args` and its `__tls_base` to `tls` with `CLONE_SETTLS`, else to the creator's
  current one; the dynamic loader binds the main program's TLS variables to that base. The
  v1 adapter's threads, whose guest sets up its own stack and TLS, reach the kernel through
  `Control::spawn_thread` with no registers to set.
- A vfork parent resumes with the `__tls_base` it had when its child took over the
  instance, whatever the child did with it.
- A process that shares its creator's memory (`clone` with `CLONE_VM` but neither
  `CLONE_THREAD` nor `CLONE_VFORK`) also starts through `thread-spawn` at the thread entry
  point. The kernel makes it a thread group of its own; its instance runs as that process
  until it exits, or its `execve` starts the new image on its own memory and instance.
- Guest threads run where the host's `Executor::spawn_thread` puts them: on a host thread
  with the tokio host, on a worker in the browser.
- Tasks on the same memory share one address-space object, which keys their private
  futexes, as Linux keys them by `mm`.

**Task lifetime.** Exec releases each task once its instance is done with it. A process
becomes a zombie, closes its files and notifies its parent only once its last thread is
gone and its leader left its memory. Reaping is Linux's `release_task`: the tasks leave the
task table immediately, even while their instances still unwind; what an instance still
needs on its way out (its queued exit, its work flag, its CPU account) stays until exec
releases the task (`put_task_struct`).

## Suspension

A syscall method returns a future. The import checks `wlk_host::can_block()` at each
entry because a JavaScript callback can temporarily prevent suspension. Imports, nested
guest calls and the runtime's placement of the first guest share one decision,
[`WaitMode::current()`](../../wlk/crates/host/src/block.rs).

| Mode | Where the guest runs | How a pending syscall waits |
| --- | --- | --- |
| `Park` | A separate host thread when the executor provides one | Park until the waker fires. The caller remains free to drive I/O and timers. |
| `Worker` | An existing worker | Block on the worker. Call nested guest functions synchronously so they never await a promise on the blocked event loop. |
| `Suspend` | The caller's event loop | Suspend through JSPI so the event loop can complete the operation. |

A `BrowserExecutor` worker continues polling its own tasks during a blocking wait.
The JS SDK uses `wlk_host::set_thread_blocking` to allow blocking on other threaded
workers only when the guest cannot suspend. It supplies the monotonic clock and warns
after each 30 seconds without a wake. The SDK owns this JavaScript-specific decision.
Process takeover, cancellation and cleanup follow the same rules in every mode.
`context_create` and `context_switch` always suspend because they switch the guest's
stack. See [SYNC-SYSCALLS.md](../SYNC-SYSCALLS.md).

Stack switching for `fork` and `setjmp`/`longjmp` works the same in all three build
configurations:

| Configuration | `setjmp`/`longjmp` | Used for |
| --- | --- | --- |
| Exception handling with exnref (default) | Wasm exceptions | Most programs |
| Exception handling plus PIC | Wasm exceptions | Dynamic linking |
| Asyncify (`WASIXCC_WASM_EXCEPTIONS=no`) | `stack-save` and `stack-restore` | `fork` (in practice bash) |

Binaryen's asyncify cannot instrument Wasm exceptions, so the asyncify configuration has
its own sysroot, `sysroot-wasixv2-asyncify`, in which `setjmp` and `longjmp` are functions
on `stack-save` and `stack-restore`. `wasixcc` runs `wasm-opt --asyncify` with
`asyncify-imports` naming the imports that unwind (`clone`, `clone3`, `stack-save`),
so only code that can reach them is instrumented. In modules of the other
configurations `stack-save` fails with `EOPNOTSUPP`. A fault writing the snapshot
discards the saved stack and returns `EFAULT`, and so does a fault writing `val`
when the call resumes. libc's `setjmp` traps on any error, since its return value
cannot carry one. A snapshot may be restored only on the instance that saved it and
while the saving frame is live; it does not survive `execve`, and after `fork` the
child's copies are valid for the frames it inherited. The deepest supported stack is
the host's unwind buffer (1 MiB per instance), past which the save faults.

## Return to guest

Every import of every ABI calls `wasix_exec::complete` after its syscall
(`lib/wasix/exec/src/lib.rs`). It is Linux's `exit_to_user_mode_loop`:

- A per-task `WorkFlag` (`wlk/crates/syscalls/src/control.rs`), raised whenever the kernel
  queues work for the task, lets the common case skip the kernel entirely.
- When it is raised, exec runs pending dynamic-link work (a `dlopen` in another thread)
  and `run_task_work`, then takes `GuestAction`s
  until none is left: `Exit`, `StartThread`, `Signal` (run a handler), `Stopped` (wait while
  the group is stopped), `Exec` (swap the image), `SwitchTask` and `VforkReturn` (vfork),
  `Fork`, `ExitMm` and `StartImage`.
- The drain ends with a look at the dynamic loader, after the last `take_pending` and before
  the guest is marked as running ([Force kill](#force-kill)): `take_pending` clears the
  notification of a loader round that began during the drain, so the round shows only in its
  gate. A round this look serves may have parked the task while work was queued for it, so
  exec drains again; the drain ends once a look finds no round for the task.
- The result is an `Outcome`: rerun the call, restart it through `restart_syscall`
  (`ERESTART_RESTARTBLOCK`), return a value or errno, return after a task switch, unwind
  (exit, `execve`, `siglongjmp`, vfork return), or unwind for asyncify.

Restart follows Linux: the first handler decides by its `SA_RESTART`, any handler can cancel
the restart through its frame, `ERESTARTNOINTR` always restarts and `ERESTARTNOHAND` and
`ERESTART_RESTARTBLOCK` never restart after a handler.

### Signal frames

The interrupted Wasm call stack stays intact under the handler, so the frame holds only
guest state a handler can clobber (`lib/wasix/exec/src/signal.rs`):

- `mcontext_t` holds the shadow stack pointer and the TLS base. `rt_sigreturn` restores
  them and the signal mask from the frame.
- `sigaltstack` moves only the shadow stack. Whether the guest runs on its alternate stack
  is read from the shadow stack pointer, as Linux's `on_sig_stack` reads the stack pointer.
- The frame goes below LLVM's 128-byte red zone, as x86-64's `get_sigframe` does, so a leaf
  function's locals survive.
- The host writes the handler's parameter count into the frame, and libc's trampoline calls
  the handler with that many of `signo`, `info` and `uctx`, so a mismatch with
  `SA_SIGINFO` is not fatal.
- A restart slot says whether the interrupted call runs again; a handler can clear it to
  get `EINTR`, the Wasm form of moving the saved program counter. musl's thread
  cancellation uses it: libc marks cancellation points in the thread descriptor, the
  trampoline records the interrupted context's mark, and `SIGCANCEL`'s handler clears the
  slot only inside a cancellation point.
- `siglongjmp` out of a handler works across host frames: the call into the handler
  returns an error carrying the Wasm exception, and the import re-raises it. Host code on
  the delivery path must pass such errors through untouched.

Function table indices 1 and 2 stay empty (`--table-base=3`), because they are `SIG_IGN`
and `SIG_HOLD`; a function there would be indistinguishable from them.

### Traps

A trap is a hardware fault: the thread group dies of `SIGSEGV`, `SIGILL`, `SIGFPE` or
`SIGBUS` with the default action, and the host's `report` says why. A trap while the group
is exiting anyway is part of its teardown and changes nothing. On a JavaScript engine a trap
carries no reliable kind, so `unreachable` kills with `SIGSEGV` rather than `SIGILL`.

## Interruption and preemption

A guest takes signals, stops and task work only on the return-to-guest path of its next
syscall. A thread blocked inside a syscall is woken at once, since every kernel wait is
interruptible as on Linux. The one exception is a kill: on Unix with the `sys` engine, the
engine's interrupt ends guest code that makes no syscalls once the task's death is certain
([Force kill](#force-kill)). The interrupt cannot resume the guest, so it serves kills only.

Blocking waits are meant to go through syscalls, as libc2's already do
(`guest/libc/src/thread/__wait.c` waits through `SYS_futex`; nothing in `guest/libc` uses the
Wasm wait instructions).

### Force kill

The kernel marks a task's `WorkFlag` killed when its death is certain, and kicks it with no
kernel lock held, as Linux's `signal_wake_up(t, fatal)` kicks a running task
(`wlk/crates/syscalls/src/control.rs`, `GroupState::complete` in
`wlk/crates/kernel/src/signal.rs`):

- SIGKILL for a task or its group, so `Machine::shutdown`, `Run::kill`, a group exit
  (`exit_group`, a returning `main`) and an `execve`'s end of the other threads
  (`zap_threads`), but for the main thread, which takes the new image (`hand_image`);
- a signal whose default action kills without a core dump, for a task that does not block it
  and is not traced (a tracer could take the signal away). Linux commits to the group's exit
  as it sends such a signal, so the task dies of it even if a handler is installed before it
  is taken (`WorkFlag::killed_by`). A core dumping signal is taken at the next syscall, so a
  handler installed meanwhile still runs.

Exec binds the kick to the engine `Interrupter` of the store the task runs on
(`lib/wasix/exec/src/kill.rs`, `ExecEnv::set_interrupter`, from `embedding::environment` and a
thread's start). The kick interrupts the store
only while it runs the task's guest code: an interrupt cancels the host futures the store has
suspended, which a task inside a syscall would lose mid-flight. A task inside a syscall needs no
kick; the kernel wakes its wait. Guest code is marked as running on every guest entry
(`asyncify::invoke`), every return to the guest from a syscall (`complete`) and every
exception an import throws into the guest (`ExecEnv::unwind_to_guest`: a handler's
`siglongjmp`, a vfork return), and as not running as a syscall enters (`ExecEnv::enter`). Each
mark is `SeqCst` against the kill bit, so either the guest sees the kill or the kick sees the
guest running. A kick records that it interrupted the store, so host code that finds the task
killed knows whether the store is interrupted:

- A killed task enters its guest no more: the call fails with the interrupt's trap.
- A killed task does not resume its guest after a syscall: its work runs again and ends it, or,
  if a kick interrupted the store, the import leaves the store at once with the trap.
- A killed task gets the trap instead of an exception thrown into its guest.
- A kick during a nested guest call (a signal handler) makes the import that made it leave the
  store with the trap.

Only the task a store was made for is interrupted. A vfork child runs on its parent's stack,
which an interrupt would end too though the parent lives on, so a vfork switch unbinds the
kick (`ExecEnv::switch`) and the child's guest code is marked as one no kick interrupts, a late
kick of the parent included: the child's kill waits for its next syscall, as before, and a
kill of the parent waits for the child to hand the store back.

The engine traps (`TrapCode::HostInterrupt`) at the guest's next poll, at a function entry or
loop header, side modules included, and wakes a `memory.atomic.wait`. Polls are compiled only
into modules of an engine with `CompilerConfig::enable_host_interrupts(true)`
([engine.md](engine.md#default-off-features)). The run ends as a trap
does (`ended`), and `fault_with_cause` finishes the pending fatal signal, so the status is the
signal's (`128 + 9` for SIGKILL). A thread an `execve` from another thread ended exits alone,
through the exit the `execve` queued for it.

The engine drops an interrupt of a store that has no guest call installed, and a top-level
call counts as running a moment before the engine installs it. A kick in between is lost, so
the CPU sampler (`lib/wasix/exec/src/cputime.rs`) kicks a killed task again on every tick
while its guest runs. TokioHost supplies cross-thread CPU clocks on Linux, Android and
macOS. Hosts without one sample at syscall boundaries and cannot retry the kick. `kill::tests::a_kick_before_the_engine_installs_the_call_is_lost` shows the window.

Tests that need a busy guest to die are ignored with `cfg_attr(not(unix), ..)` and the reason
"needs the engine to interrupt a busy guest". Tests that need a busy guest to run a handler,
stop, or be preempted are ignored with "needs a resumable engine interrupt". A test that only
needs a thread to be blocked should block in a syscall (a futex wait), not in
`memory.atomic.wait`.

### Current limitations of interruption

These hold on every backend, except where [Force kill](#force-kill) ends the guest.

#### Busy guests

A guest that computes without syscalls dies of a kill at once ([Force kill](#force-kill)), on
Unix with the `sys` engine and a module compiled with the interrupt's polls
([engine.md](engine.md#default-off-features)). It takes no other signal, stop, asynchronous
`pthread_cancel` or timeout until its next syscall, and on other platforms and engines no kill
either: there `Machine::shutdown` waits for it. An `execve` from another thread waits for a
computing main thread's next syscall, which takes the new image. Whatever shares its host
thread starves while it computes. On native every guest thread, the initial process's
included, has a host thread of its own ([SYNC-SYSCALLS.md](../SYNC-SYSCALLS.md)), so a kill sent from its
embedder's executor runs; in a browser, and on a host that starts no threads, the initial
process runs on its embedder's thread, and such a kill never runs. In practice:

- Handlers for `SIGINT`, `SIGTERM`, `SIGALRM` and other asynchronous signals run late;
  CPython's `while True: pass` never raises `KeyboardInterrupt`. A v1 guest's libc keeps the
  dispositions itself and has a handler for every signal, so only `SIGKILL` force-kills it.
- `SIGSTOP` and `SIGTSTP` do not stop a computing process.
- Stop-the-world GCs and profilers that signal every thread can hang until the computing
  thread makes a syscall, and signal-based schedulers (Go's `SIGURG` preemption) do not
  preempt tight loops.

#### Atomic waits

A thread in `memory.atomic.wait32` or `wait64` blocks its host thread in the engine's own
wait queue, which the kernel does not know. A kill ends the wait (the engine's interrupt wakes
it; `exit_group_ends_a_thread_blocked_in_an_atomic_wait` in
`lib/wasix/runtime/tests/machine.rs`), but a signal and `FUTEX_WAKE` do not, and `memory.atomic.notify` wakes no `FUTEX_WAIT`. Code that uses the
`__builtin_wasm_memory_atomic_wait*` builtins directly, and modules from other toolchains,
are affected; pthreads, C11 threads and C++ atomics built against libc2 are not. The
kernel side of a futex-backed atomic wait (`AtomicWait`, `wlk/crates/syscalls/src/control.rs`)
exists, but no import reaches it.

wasm-ld's once-initialization in shared-memory modules and shared side modules also waits
with the instruction while another thread copies data segments; its `notify` uses the
instruction too, so the two meet in the engine's queue.

#### Extension waits

A guest waiting in an extension's import (windows, WebGPU, media) holds its thread and
polls for pending work periodically. The import returns once work is pending
(`InstanceContext::pending_work`, `lib/extension/src/lib.rs`), and the work runs at the
guest's next syscall. An import that calls the runtime's yield on its way back
(`InstanceContext::system_yield`) runs it there instead, so a guest that waits again and
again with no syscall of its own still takes its signals and its end. The window and media
waits do; WebGPU's does not yet, so its guest needs a syscall between waits. An import that
is not a syscall counts as guest code: a kill interrupts the store and drops the import's
future.

#### Side-module start functions

A side module's start function runs while the library loads, with the process's other
threads parked. One that loops holds the process.

#### Memory growth of v1 modules

A v1 module that defines its own memory, rather than importing it, keeps its own maximum
and can grow into the adapter's scratch window. See
[wasix1-adapter.md](wasix1-adapter.md#memory-and-layouts).

## Asyncify

`wasix-exec`'s `asyncify` module (`lib/wasix/exec/src/asyncify.rs`) is the machinery of the
asyncify configuration and knows no ABI: wasixv2's `clone`, `clone3`, `stack-save` and
`stack-restore` use it (`lib/wasix/exec/src/fork.rs`), and so do v1's `proc_fork`,
`stack_checkpoint` and `stack_restore`. It runs on `wasmer-asyncify` (`lib/asyncify`), which
wraps a module's `asyncify_*` exports and the engine-level call loop. Exec recognizes an
instrumented module by those exports and needs `__stack_pointer` exported.

- **Levels.** Every call the host makes into an asyncify instance goes through
  `asyncify::call` and is one level: the entry point, plus the signal handlers and vfork
  returns the host runs from inside imports on top of it. An unwind reaches only the
  innermost level's call, because host frames sit between levels.
- **Unwind and rewind.** An import asks for the stack with `asyncify::unwind(request)` and
  returns. The guest unwinds to the level's call, which carries out the request and rewinds
  by calling the same function again. The rewinding guest calls the import again, which
  takes the outcome with `asyncify::resumed` and returns it. An import that unwinds must not
  apply its effect twice; wasixv2's `clone` is wrapped so the kernel sees it once.
- **Save and restore.** `Save { slot }` records the level's stack and resumes with an id
  that includes a per-instance generation; the import writes it into the `jmp_buf`, so a
  copied `jmp_buf` restores the same stack, as on Linux. `asyncify::restore(id, val)`
  discards the guest stack up to the level that saved `id`, through host frames as an
  exception does, and that level rewinds the saved stack, which is `longjmp`'s contract.
  A stack can be restored only while its level runs, and stays restorable until the host
  sees that its frame returned. One case cannot be told apart and is unsupported: a copy of
  a `jmp_buf` kept aside while the same frame sets it again at the same depth.
- **Fork.** `Fork { child, tag }` copies the instance for the task `child` and resumes both
  sides with `tag`. Only the outermost level can fork; `asyncify::whole_stack` tells an
  import whether it runs there, and is what `UserMemory::can_duplicate` answers.
- **Unwind buffer.** Each instance unwinds into a 1 MiB buffer. When exec knows the image's
  layout (`__stack_pointer`, `__data_end`, `__heap_base`), the buffer is reserved just above
  the heap base and backed on first use; otherwise it grows at the end of memory. A deeper
  stack than the buffer holds traps.

Asyncify modules cannot be dynamically linked: dylink refuses a dynamic image that exports
`asyncify_*`.

## Fork

Fork is `clone` without `CLONE_VM` in the asyncify configuration:

1. The kernel asks the caller's address space whether it can be duplicated and fails with
   `ENOSYS` when it cannot, as Linux has no fork without an MMU. Only an asyncify instance
   whose import runs at the outermost level says yes.
2. `copy_process` copies descriptors, filesystem context, signal handlers, credentials and
   the address space's mappings and break, and leaves `GuestAction::Fork` for the caller.
3. Exec unwinds the stack, copies linear memory and the exported mutable globals
   (`__stack_pointer`, `__tls_base`) into a new instance on a host thread of its own, and
   rewinds both. clone's writes that Linux makes after `dup_mm` land after the copy, each in
   its own address space (`CLONE_PARENT_SETTID` in the parent's, `CLONE_CHILD_SETTID` and
   `CLONE_SETTLS` in the child's).
4. The child has only the thread that forked, which may be any thread of the parent; it
   rewinds into that thread's entry point (`_start` or `wasixv2_thread_start`).

On Linux hosts fork copies little:

- **Sparse copy** (`lib/wasix/exec/src/memory_image.rs`, `pagemap.rs`). The copy holds only
  the pages the parent touched, read from `/proc/self/pagemap` (probed once; without it, and
  on other hosts, the whole memory is copied), less those that read zero. The parent's other
  threads keep running during the copy: each child page is the parent's page at some instant
  of the fork, and no write made before the fork is missed.
- **Frozen image** (`lib/wasix/exec/src/base.rs`). Once instantiation filled a process's
  memory and before guest code runs, the touched pages go into a sealed memfd and the memory
  is mapped over it `MAP_PRIVATE | MAP_FIXED`. Parent and children share those pages
  copy-on-write until `execve`; a fork child maps the same image and receives only the pages
  the parent wrote since. Ranges given back after a shared object are mapped from the image
  again and zeroed, never left anonymous, so a host `MADV_DONTNEED` never exposes stale
  image data.
- **`MADV_WIPEONFORK`** ranges are left out of a sparse copy and zeroed in a full one.
- **Shared mappings** are not copied; the child shows the same shared object.

With `CLONE_VFORK` and no `CLONE_VM`, the parent's clone returns only once the child
released the memory by exiting or `execve` (`VforkWait`, Linux's `wait_for_vfork_done`); the
wait is killable.

Not supported: a new stack (`newsp`) is `EINVAL`, and fork from a signal handler is
`ENOSYS`, since host frames separate the handler from the stack below it.

## Vfork

vfork works in all three configurations, from setjmp rather than from a stack copy:

1. libc's `vfork` is a macro that calls `setjmp` in the caller's frame, then `clone` with
   `CLONE_VM | CLONE_VFORK`, which returns 0.
2. The kernel creates the child on the parent's address space and blocks the parent task.
3. Exec switches the instance's current task to the child (`GuestAction::SwitchTask`); a
   task switch is one field, `ExecEnv::task`, which every import reads on entry.
4. When the child calls `execve`, the new image starts in its own instance. When it exits or
   a signal kills it, it leaves its memory (`exit_mm`, which releases the parent) before it
   becomes a zombie, in Linux's `do_exit` order.
5. Either way the instance switches back to the parent and the host calls libc's exported
   `wasixv2_vfork_return(child)` from within the child's last call; it `longjmp`s to the
   vfork point, which returns the child's pid.

The parent's wait is killable. If the parent dies while it waits (a fatal signal, its
group's exit, another thread's `execve`), the instance runs the parent's `exit_mm` on the
shared memory (`GuestAction::ExitMm`), so its robust futexes and `clear_child_tid` are
handled, and the instance goes on running the child without ever returning to the parent.
The parent's death takes effect at the child's next return to the guest, so a child stopped
by job control or in an uninterruptible wait delays it.
If another thread's `execve` takes the leader's image, the new image starts on an instance
of its own (`GuestAction::StartImage`) and the old instance ends with the child.

libc keeps the stack of vfork points per thread, so threads vfork independently. Returning
from the function that called `vfork` is undefined, as on Linux. A call that bypasses the
macro (`(vfork)()`, a function pointer, FFI) reaches libc's `vfork` function, which is `fork`
without the atfork handlers; without asyncify it fails with `ENOSYS`, and its deprecated
declaration makes the compiler say so. The function exists because autoconf's
`AC_FUNC_FORK` would otherwise define `vfork` as `fork`.

## Coroutines

WASIX v1's context API (`context-create`, `context-switch`, `context-destroy`) carries over as
`wasixv2` extension functions (`lib/wasix/exec/src/contexts.rs`); greenlet uses it directly.
Its C interface (`<wasix/context.h>`) is in `lib/wasix/codegen/compat-libc`. Each context
runs as a separate engine call on the instance's store.

The contract is in `ext.wit`. Ids belong to one task's group. Destroying the main or current
context, an unknown id or one already destroyed is `EINVAL` (v1 keeps its idempotent destroy
through `GuestFunctionOperations::with_idempotent_context_destroy`). Returning from an entry
function is a fatal fault. Only the main context creates processes, and `execve` and exit end
every context.

While a signal handler runs on the task, `context-switch` and `context-destroy` return
`EOPNOTSUPP` before touching any context: switching away would suspend the host frame that
pops the signal frame and restores the mask. `signal::deliver` holds a `signal::Delivery`
guard on a per-instance counter (`ExecEnv::signal_deliveries`) from before it pushes the frame
until the handler returns. Nested deliveries count up; the guard drops on a normal return, on
an error passing through (a `siglongjmp` out of the handler, an exit, a kill) and when the
delivery is cancelled, so after the last handler ends, switching works again. A jump within a
handler leaves its delivery active. `context-create` is not restricted. The v1 adapter delivers
signals its own way and keeps v1's behaviour.

## Function tables

`call-dynamic`, `reflect-signature` and the closure calls exist because a guest cannot call
through a signature chosen at run time, inspect a table entry's type, or create a function;
libffi needs all three. They keep wasix-libc's C shapes (`<wasix/call_dynamic.h>`,
`<wasix/closure.h>`, `<wasix/reflection.h>`, in `lib/wasix/codegen/compat-libc`).

- **Finding the table.** The table is `__indirect_function_table` and nothing else
  (`TableMetadata::bind`, `lib/wasix/exec/src/function.rs`): the module's own export, or, for
  a position-independent module, its `env` import of that name, which exec can ask an
  instance for. A module with neither cannot use `call_dynamic`, `reflect_signature`, the
  context calls or closures.
- **`call-dynamic`** (`lib/wasix/exec/src/function.rs`) calls a table entry with packed
  argument and result buffers. A call is strict unless it passes `CALL_DYNAMIC_LAX` (0x2);
  bit 0x1, WASIX v1's "strict" flag, is retired and rejected with `EINVAL`, as is every
  other unknown bit. Strict mode requires the buffers to match the signature exactly. Values
  are packed at their natural width with no padding, and a buffer holds a prefix of whole
  values: a value that does not fit is not partly read or written. Lax
  mode tolerates arity mismatches, because C code routinely calls through a function pointer
  of the wrong arity (K&R casts, CPython's `METH_NOARGS`, GLib callbacks): missing arguments
  are zero, extra bytes are ignored, and the result tail is zeroed. On the JavaScript engine
  a `v128` parameter or result is `EOPNOTSUPP`.
- **Closures** (`lib/wasix/dylink/src/runtime/closures.rs`) come from per-type stub pools.
  The host generates one module per function type exporting a batch of stubs; stub *k* reads
  its backing function and environment from entry *k* of a descriptor array in host-owned
  memory, so a batch is compiled once per type and can be cached. `closure-allocate` reserves
  a table slot without knowing the type, because libffi fixes a closure's code address in
  `ffi_closure_alloc` before `ffi_prep_closure_loc` gives its type; `closure-prepare` then
  writes the slot in every thread's table, through the same all-store transaction dynamic
  linking uses. That one table write per closure is the price of libffi's API order.
  `closure-prepare` checks the backing function's `(i32, i32, i32) -> ()` signature. Freed
  slots are reused, so a call through a freed closure is undefined guest behaviour, not a
  guaranteed trap; the guest synchronizes `closure-free` against calls in flight.

### Reflection

`reflect-signature(index, arguments, arguments-len, results, results-len, result,
result-size)` writes a size-versioned `reflection-result` record of `{flags, arguments,
results}`, three `u32`s, 12 bytes in its first version. `result-size` below 12 is `EINVAL`;
bytes past the known record are zeroed, so later versions only append fields. If either
type buffer is too small the record is still written and the call returns `EOVERFLOW`
without touching either buffer, so a probe with two empty buffers learns both counts. Any
other error (an empty slot, an index out of range) writes nothing. compat-libc's
`wasix_reflect_signature` translates the record to its C struct; the v1 adapter translates
it to v1's 6-byte record.

### Function table stability

The `reflection-cacheable` flag promises a slot's **signature** for the lifetime of the
process image. Source-aware loading scans the main and side modules once for writes to the
ABI table (`table.set/copy/init/fill/grow`), untrusted table imports and exported aliases.
Only compact analysis results survive the borrowed-byte scan. Reflection does an O(1)
check; no new allocation, code scan or guest instrumentation occurs on the call path.
Reusable closure slots are never cacheable, including after free or reprepare.

For dynamic images, a true answer seals the promise against later `dl_open`: any new
module or dependency that could invalidate it fails with `ENOEXEC` and a diagnostic before
its active elements, start function or constructors run. The loader permits table-base-relative
elements only within reserved new slots. Lazy resolution may change a target but preserves
its signature. Loading an unproven module before the first true report is allowed and makes
future answers false. Normal calls and signal callback validation do not seal the table.

Compiled-only embedding without source analysis (`run_module` and admitted modules), missing
source, unverified instantiation hooks and unrecognized table layouts conservatively report
false. A trusted host extension can guarantee `preserves_table_signatures` (default false).
The audited wasm C-API extension does so: its callback table is read-only and never enters
its guest handle map, whose table mutation operations act on separately created tables.
Registering that extension therefore does not disable CLI/CPython signature caching. An extra
exported table alias is treated as externally mutable; the canonical export to the trusted
ABI runtime is allowed. The v1 adapter keeps its historical `__wasix_exec_table_stable`
behavior independently; v2 never relies on that guest assertion.

## Dynamic linking

The host instantiates and links side modules; libc2 decides policy and runs user code. On
Linux all of ld.so is userspace, but Wasm has no instruction to compile or instantiate a
module, so whatever creates code must be the host. Three things make the host's part more
than one instantiation: every thread is its own instance and needs every library; a dynamic
main imports from its libraries, so they load before any guest code runs (`PT_INTERP`'s
job); and each instance has its own `__stack_pointer`, `__tls_base` and memory and table
bases. The work lives in `wasix-dylink`, next to exec, so the kernel stays engine-free.

| Host (`wasix-dylink`) | libc2 |
| --- | --- |
| Read `dylink.0`, plan memory, table slots and symbol bindings | The search list: `LD_LIBRARY_PATH`, the defaults |
| Instantiate each library in every instance of the process, and in new threads | `RTLD_*` flags, `dlerror()` |
| Open candidates through the kernel's `openat` path, with the caller's credentials and namespace | Run constructors, after the link |
| Load the main module's dependencies and `LD_PRELOAD` at startup | |

- **Modules load as built.** The engine runs each module's start function; the loader calls
  the relocation helpers wasm-ld generated (`__wasm_apply_data_relocs`,
  `__wasm_apply_tls_relocs`, `__wasm_init_tls`). These call no import. No user code runs
  during a link, so a link cannot re-enter the loader, deadlock on guest locks or unwind host
  frames.
- **Memory and TLS come from the host**, carved from pages the kernel's address-space manager
  hands out, never from `malloc`: a thread stopped while holding the `malloc` lock could not
  allocate its own TLS. (WASIX v1 is the exception; see the dylink README.)
- **All threads at once.** A load parks every other thread of the process through task work,
  not a signal, so a thread that blocks all signals cannot stall `dlopen`. Every store
  instantiates the new libraries and fills its table before the graph is published, and a
  failed load is rolled back in every store.
- **Policy.** Symbols bind at load time, as in musl. `RTLD_LAZY` defers only missing direct
  function imports, through a forwarder that traps with `SIGILL` if called unresolved.
  Nothing is ever unloaded, so `dlclose` drops a reference and `RTLD_NODELETE` changes
  nothing.

`dlsym` with `RTLD_DEFAULT` (handle 0) searches the global scope, as handle 1, the main
program, does; both are always valid. The main's residency is no reference: `dl_close(1)`
releases only what a `dl_open(NULL)` returned, so n successful opens of a module allow n
closes and a further close is `EINVAL`. A `dl-open` flag outside `dl-flags`, or neither
`RTLD_LAZY` nor `RTLD_NOW`, is `EINVAL`. A side module whose `wasixv2.abi` descriptor the host
refuses (as for a main) fails to load with `ENOEXEC`. On every failure, except an `EFAULT` on
`err` itself, both calls write at most `err-len - 1` message bytes and a NUL into `err`
(`load::reported`).

Unsupported: caller-sensitive operations (a non-zero `caller-addr`, and `dlsym` with
`RTLD_NEXT`, are `EOPNOTSUPP`), asyncify modules, active data segments in dynamic modules,
side modules that define their own table, and missing `GOT.func`, `GOT.mem`, data or TLS
references.

[lib/wasix/dylink/README.md](../../lib/wasix/dylink/README.md) is the detailed reference:
load order, startup, caching (`DylinkCache`), the browser profile and WASIX v1 specifics.

## Guest memory

`lib/wasix/exec/src/memory.rs` is guest memory as the host reaches it. It implements the
kernel's `UserMemory`, places shared objects (`MAP_SHARED` anonymous memory, SysV segments,
memfd and `/dev/shm` files) inside the memory's host reservation, and enforces the low
guard: the first 64 KiB of a stack-first module with at least 128 KiB of stack are
read-only on the host, so a store
through a null pointer kills with `SIGSEGV`. An ABI decides whether its images get the guard
(`Abi::low_guard`, `Abi::guardable`). The kernel-side model (page protection, the guard's
semantics, locked memory) is in [kernel.md](kernel.md).

## Host and executor

Guest threads, timers and blocking work run on the embedder's `Host` and
`Executor` (`wlk/crates/host`); exec starts each guest thread through
`Executor::spawn_thread`. See [Host](host.md).

## Current limitations

- No interruption between syscalls but a kill, and atomic-wait instructions bypass the kernel; see
  [Current limitations of interruption](#current-limitations-of-interruption).
- An import called from a start function cannot wait
  ([Start functions that call imports](#start-functions-that-call-imports)).
- Statically linked modules report no cacheable signatures
  ([Function table stability](#function-table-stability)).
- Fork needs the asyncify configuration and is unavailable from signal handlers; asyncify
  modules cannot be dynamically linked.
- `dlsym` with `RTLD_NEXT`, and any non-zero `caller-addr`, are unsupported (`EOPNOTSUPP`).
- Browser-specific limits are in [browser.md](browser.md); Linux-level gaps in
  [compatibility.md](compatibility.md).
