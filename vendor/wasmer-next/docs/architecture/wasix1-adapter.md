# WASIX v1 adapter

Programs built for WASIX v1 or WASI preview 1 run unchanged on the WASIX v2 kernel through
`wasix-v1-adapter` (`lib/wasix/v1-adapter`). The adapter serves the import modules wasix-libc and
WASI toolchains use:

| Module | What it is |
| --- | --- |
| `wasi_snapshot_preview1` | WASI preview 1 |
| `wasi_unstable` | WASI snapshot 0: preview 1 with older layouts for four calls |
| `wasix_32v1` | The WASIX v1 extensions, wasm32 |
| `wasi` | wasi-threads' `thread-spawn` (also accepted from `wasi_snapshot_preview1` and `wasi_unstable`) |
| `wasix_http_client_v1` | The historical WAI HTTP client extension, served by an embedder provider (with `canonical_abi.resource_drop_client`) |

There is no other runtime: the legacy `wasmer-wasix` implementation is removed, and every
WASI and WASIX v1 program that the CLI, C API, N-API, SDK or Swift bindings run goes
through this adapter. `Abis` selects it for each image from the module's imports
(`Wasix1::matches`).

## Where it lives

`Wasix1` (`lib/wasix/v1-adapter/src/lib.rs`) is a second `Abi` of the execution layer, next to
the native `wasixv2` ABI ([execution.md](execution.md#abis)). The facade registers it after
`wasixv2` when its `wasix1` feature is on, which it is by default. Because `Abis` selects per
image, a v1 program may `execve` a v2 one and the other way round.

**The kernel stays v1-free.** Every v1 import is a shim that calls `Syscalls` and then runs
exec's ABI-neutral return-to-guest path (`wasix_exec::complete`), exactly as the generated v2
shims do. The trace layer (and any other syscall layer) therefore sees a v1 program as the v2
calls it makes. Anything v1 needs that Linux lacks lives in the adapter: preopens, rights, v1
layouts and errno numbers, `args_get` over the startup block, per-process compat state
(`lib/wasix/v1-adapter/src/process.rs`, keyed by pid).

| Path | Contents |
| --- | --- |
| `src/imports.rs` | The table of every v1 import, its signature and how it is served |
| `src/shim.rs` | `Frame` and the one pattern every shim follows |
| `src/calls/` | The shims, one file per syscall family |
| `src/abi/` | v1 constants and struct layouts (`GuestLayout` with explicit offsets) |
| `src/memory.rs` | `CompatMemory`: guest memory plus the scratch window |
| `src/rights.rs` | WASI rights on descriptor slots |
| `src/instance.rs` | Entry points, signal delivery and vfork resumption as wasix-libc expects them |
| `src/http.rs`, `src/calls/http.rs` | The HTTP client extension |

Rule for contributors: map v1 semantics onto Linux ones in the shim; never add v1 behaviour
to the kernel.

## The import table

`imports::TABLE` is the single list of the v1 surface. Each entry is a `Stub`:

- `Shim`: served by a function in `src/calls/`.
- `Pending`: not implemented; returns `NOSYS`, or traps for a call without a result.
- `Unsupported`: deliberately not served; returns `NOTSUP`.

Every import is a `Shim` except `proc_snapshot`, which is `Unsupported`; no `Pending` entries
remain. The test `every_import_links` (`tests/guest.rs`) links every entry, which fails
for a `Shim` entry without a shim.

## Memory and layouts

**Layouts.** v1 structs are hand-written `GuestLayout` impls with explicit offsets.
`tests/layout.rs` checks them against `wasix-v1-types` (`lib/wasix/v1-types`, a dev
dependency only) and wasix-libc's static assertions, which win where the two disagree.

**Translation through scratch.** v2 calls take guest addresses. A shim that must hand the
kernel a struct with a different layout builds it in a 16 MiB scratch window at the top of
the 32-bit address space (`SCRATCH_BASE = 0xFF00_0000`), above anything the guest's memory
can reach, and reads results back from there. Buffers and iovec arrays have the same layout
in both ABIs and pass through untranslated, so bulk data is still copied once. A guest
address inside the window fails with v1's `MEMVIOLATION` (the adapter's mapping of
`EFAULT`), except for the shim's own values during its call.

**Keeping memory below the window.** The adapter's `Abi::memory_limit` is `SCRATCH_BASE`.
For a module that imports its memory, as wasix-libc output does, exec creates the memory with
that maximum, so neither the kernel nor the guest's `memory.grow` can reach the window. A v1
module that defines its own memory keeps its own maximum and can grow into the window; this
is a known gap.

## Startup and preopens

`_initialize` runs if exported, then `_start`; returning from `_start` is `exit(0)`.

Preopens are v1's: the root (`/`) on descriptor 3, the working directory (`.`) on 4, and the
root again on 5, opened on the process's first v1 call (`src/calls/startup.rs`). Programs
and tests that hard-code these numbers keep working. As under v1, closing a preopen succeeds
and leaves it open, since wasix-libc keeps routing paths to it, until another file is
renumbered onto it.

wasix-libc finds preopens by probing descriptors from 3 upward and stops at the first that is
not a preopen. A program started with descriptor 3 already open (`3>file`, a socket passed by
a parent) therefore sees no filesystem, as under v1. Moving inherited descriptors out of the
way would break the programs they are passed to, so this stays a limit.

## Rights

WASI rights are kept by the adapter, not the kernel: each descriptor slot carries an opaque
attachment (`rights::Record`) with its base and inheriting rights. The kernel only stores and
copies attachments with the descriptor.

- A call that needs a right the descriptor's base rights lack fails with `ACCES`
  (`rights::require`).
- `fd_fdstat_set_rights` can only reduce rights; asking for more is `NOTCAPABLE`.
- A kernel namespace-boundary error (a lookup or mutation outside what the preopen
  exposes) is reported as `NOTCAPABLE`, as v1 did (`src/errno.rs`).
- Descriptors the adapter did not create (inherited, or made by a v2 program before
  `execve`) get rights inferred from their file type.

## Signals

wasix-libc keeps its own disposition table and runs every handler, and its default actions,
from one export, `__wasm_signal(sig)`; the host only decides that it runs and restores the
mask afterwards (`src/calls/signal.rs`).

- Each thread runs handlers through its own instance's `__wasm_signal`; libc names it once
  per process, at startup.
- The first `callback_signal` installs a placeholder kernel handler for every signal libc
  may handle, except those ignored at startup (so `execve` keeps them ignored) and those whose
  default action is to ignore them (`SIGCHLD`, `SIGCONT`, `SIGURG`, `SIGWINCH`). v1 never
  delivered those, and a handler would turn every child's exit into `EINTR`.
- libc holds signals back by naming an export it does not have, `__wasm_signal_blocked`; that
  is the calling thread's mask, since v1 libc never sets one itself.
- wasix-libc before v2026-07-30.1 holds signals in `pthread_create` and never ends the hold;
  the adapter's thread spawn ends it, as the compiled-out `__restore_sigs` would have.
- The placeholder has no `SA_RESTART`: as under v1, no handler restarts a call.
- libc's main thread calls itself `0x3fffffff`, which `thread_signal` maps to the main
  thread.

## Threads and futexes

A v1 thread is a Linux thread (`CLONE_VM | CLONE_FS | CLONE_FILES | CLONE_SIGHAND |
CLONE_THREAD | CLONE_SYSVSEM`) started on a new instance at `wasi_thread_start(tid,
start_arg)`; returning from it ends the thread. `futex_wait`, `futex_wake` and `futex_wake_all`
are Linux private futexes. `futex_wait` succeeds unless the address is bad, because wasix-libc
traps on any error; a changed value or an interruption counts as woken.

## Processes

- **vfork.** The kernel's vfork model is reused unchanged
  ([execution.md](execution.md#vfork)). After `proc_fork_env` (wasm-exceptions builds) the
  parent resumes when the child's `proc_exec*` or `proc_exit2` returns to it, and libc then
  longjmps to the vfork point itself. In asyncify builds vfork is `proc_fork` without a memory
  copy: the stack is saved at the call and the parent rewinds it when the child ends. A vfork
  child's compat state is a copy of its parent's.
- **fork and setjmp.** In asyncify builds, `proc_fork` with a memory copy is the kernel's fork
  served by exec's asyncify machinery, with the compat state carried to the child.
  `stack_checkpoint` and `stack_restore` are exec's saved stacks, as v2's `stack-save` and
  `stack-restore` are. Both return `NOTSUP` from a module that is not asyncify-instrumented.
- **Spawn.** `proc_spawn*` is `posix_spawn` inside one import: vfork, the file actions and
  dispositions as the child, `execve`, and the parent resumes. The old bus-style
  `proc_spawn` refuses `chroot` and extra preopens with `NOTSUP`.
- **Package commands.** v1 applied a command's `wasi` annotation (`exec-name` as `argv[0]`,
  `main-args`, `env`) whenever a program started `/bin/<name>` or `/usr/bin/<name>`, and
  packages rely on it (an `npm` command is the node atom with `main-args`). `proc_exec*` and
  `proc_spawn*` apply the `CommandDefaults` the facade registers
  (`Machine::set_wasix1_command_defaults`) to each `execve` candidate that names a command's
  file, by any path. `main-args` go after `argv[0]`, and an `env` entry is added only if the
  environment does not already name it. The facade maps command names to files when the
  first process starts. A command that is a `#!` script's interpreter gets none, and a
  native v2 `execve` gets plain Linux semantics.
- **File modes.** Files v1 programs create are `0777` before the umask: v1 has no mode bits,
  and wasix-libc sends none (its `chmod`, `fchmod` and `umask` do nothing), so a script a v1
  program writes must stay runnable.
- **`proc_parent`** returns the parent as the caller's pid namespace sees it.

## Terminal

`tty_get` and `tty_set` map onto `TIOCGWINSZ`, `TIOCSWINSZ`, `TCGETS` and `TCSETS` on the
stdio descriptors. Without a terminal the modes are compat state with v1's defaults.
`tty_set` takes `u32` dimensions and keeps only the low 16 bits of each, as Linux's
`winsize` holds them (`WindowSize::from_u32`). The
"line feeds" flag is compat state either way, since v1 never applied it.

Non-terminal host stdio, and a guest pipe on descriptors 0-2, report the `REGULAR_FILE`
file type (`HOST_STREAM_FILETYPE` in `src/calls/fs.rs`) rather than the FIFO each is.
Published EdgeJS packages need it: on `UNKNOWN`, Node discards stdout and reads stdin as
empty, so a `spawnSync` child's piped output never arrives. Other guest pipes report
`UNKNOWN`; switching back to `UNKNOWN` is a product call.

## Networking

- v1 sockets are Linux sockets in the guest's network namespace. `addr_port` becomes a
  `sockaddr` in scratch, data moves through the guest's iovecs, and sends never raise
  `SIGPIPE` (`MSG_NOSIGNAL`), as under v1.
- `poll_oneoff` is one `ppoll`. A clock subscription with a timeout of 0 never fires
  (wasix-libc relies on this), and only the realtime and monotonic clocks can be waited on.
- epoll keeps v1's 24-byte `epoll_data` in a side table that belongs to the epoll set's open
  file and is shared by every descriptor of the set.
- `CONNECT_TIMEOUT` and `ACCEPT_TIMEOUT`, which Linux lacks, are kept per socket and applied
  by `sock_connect` and `sock_accept`; blocking TCP connects default to 30 seconds.
  A blocking `sock_connect` waits through nonfatal signals and leaves them queued, as v1 did
  (`wait_connect` in `src/calls/poll.rs`); a native v2 `ppoll` returns `EINTR` instead.
- `resolve`, which v2 dropped, is a stub resolver in the adapter (`src/calls/resolve.rs`):
  numeric names, `/etc/hosts`, then DNS to the `/etc/resolv.conf` servers over the guest's own
  sockets, so network policy and tracing see its traffic.
- `port_*` calls go through `NETLINK_ROUTE` (`src/calls/port.rs`). Bridging and DHCP reach
  the embedder's network provider when one is configured. Route lifetimes
  (`preferred_until`, `expires_at`) are passed to the provider and are `NOTSUP`
  without one.

## Clocks

`clock_time_set` replaces a per-process offset for the selected v1 clock, without a
capability check. Clock reads and absolute poll subscriptions use it, threads share it, fork
copies it and a new image starts without it. The kernel's clock is untouched.

## Function tables and dynamic linking

`call_dynamic`, `reflect_signature`, `closure_*` and `context_*` are served by exec's
function-table operations with v1's buffer conventions selected per call
(`src/calls/function.rs`); see [execution.md](execution.md#function-tables). `dlopen`,
`dlsym` and `dl_invalid_handle` use the same dylink loader as v2, with v1's path, handle and
symbol-scope policy; the differences (exported hidden symbols resolve, the host runs side
module constructors, TLS for new threads is allocated in the guest) are described in
[lib/wasix/dylink/README.md](../../lib/wasix/dylink/README.md).

## WASIX v1 extensions in v2

WASIX v1 has about 95 calls of its own. In v2 most became their Linux counterparts, and only
those Wasm cannot express from the guest remain extensions. Their C interface (the
`<wasix/...>` headers `context.h`, `call_dynamic.h`, `closure.h`, `reflection.h`,
`function_pointer.h`, `value_type.h`, and v1's function names) is kept as standalone sources
in `lib/wasix/codegen/compat-libc`, which v2 programs compile and link alongside libc2, so
code using them ports between v1 and v2.

| WASIX v1 | v2 |
| --- | --- |
| `sock_*`, `proc_exec*`, `proc_fork*`, `proc_exit2`, `proc_id`, `proc_parent`, `proc_join`, `proc_signal`, `proc_signals_get`, `thread_exit`, `thread_id`, `thread_join`, `thread_signal`, `thread_sleep`, `thread_parallelism`, `futex_*`, `epoll_*`, `fd_dup2`, `fd_fdflags_*`, `fd_pipe`, `path_open2`, `chdir`, `getcwd`, `tty_get`, `tty_set`, `sched_yield` | Their Linux syscalls |
| `proc_spawn*` | musl's `posix_spawn`, through `vfork` and `execve` |
| `thread_spawn`, `callback_signal`, `context_*`, `dlopen`, `dlsym`, `dl_invalid_handle` | `thread-spawn`, `signal-callback-register`, `context-*`, `dl-*` |
| `call_dynamic`, `reflect_signature`, `closure_*` | The same ([Function tables](execution.md#function-tables)); v1's strict flag 0x1 becomes the default and its lax mode `CALL_DYNAMIC_LAX`, v1's buffers keep their partial-value packing, and the 12-byte reflection record is narrowed to v1's 6 bytes (`EOVERFLOW` past `u16`) |
| `proc_snapshot` | Nothing: returns `NOTSUP` (WASIX v2 has no checkpoint import) |
| `stack_checkpoint`, `stack_restore` | `stack-save`, `stack-restore`, for asyncify modules |
| `port_*` | Dropped: interfaces, addresses and routes are netlink; bridging and DHCP are the embedder's network configuration, as they are userspace on Linux |
| `resolve` | Dropped: libc resolves through `/etc/resolv.conf` over sockets, as on Linux |

## Current limitations

- **wasm64.** `wasix_64v1` modules are refused (`V1Flavor::unsupported_reason`), by
  `execve` with `ENOEXEC`, by the CLI and by the C API: the kernel's address spaces are
  32-bit.
- **Snapshots.** `proc_snapshot` returns `NOTSUP`. Journaling and old journal formats are not
  supported ([compatibility.md](compatibility.md#recording-snapshots-and-journals)).
- **Ignored-by-default signals.** `SIGCHLD`, `SIGCONT`, `SIGURG` and `SIGWINCH` never reach
  v1 handlers, as under v1, so v1 `less`, `vim` or a shell miss window size changes and child
  exits by signal.
- **Descriptor 3.** A program started with descriptor 3 open sees no preopens.
- **`setjmp` frames.** A `longjmp` must target a still-live frame; v1 binaries that resurrect
  a returned `setjmp` frame do not work.
- **Own memory.** A module that defines its own memory can grow into the scratch window.
- **Interruption.** v1 programs share the execution layer's
  [interruption limits](execution.md#current-limitations-of-interruption); in the v1 C suite
  the cases that wait in `memory.atomic.wait` and expect a handled signal to end the wait, or
  a kill to end it in a vfork child, are excluded (`tests/wasm_tests/excluded.txt`). v1 libc
  installs a handler for every signal, so only `SIGKILL` ends a busy v1 guest.
- **Reflection.** Statically linked modules report no cacheable signatures
  ([Function table stability](execution.md#function-table-stability)).
- **Dynamic linking.** v1's `dlclose` never unloads, so a side module's `atexit` destructors
  run at exit. Startup side-module constructors that use `std::cout` before the main
  module's libc++ initialization fail, as under v1.

## Tests

Rust tests (WAT guests per syscall family, `layout.rs`, `dynamic.rs`) and the C/C++ fixture
suite live in `lib/wasix/v1-adapter/tests/`; `make test-wasix1` runs them. The fixture suite needs
a v1 compiler and is skipped without one. See
[testing.md](../workflows/testing.md#wasix-v1-adapter).
