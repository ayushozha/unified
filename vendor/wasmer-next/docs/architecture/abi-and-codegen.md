# Guest ABI and code generation

WASIX v2 exposes the Linux syscall interface to wasm32 guests. This document
covers the guest-visible ABI, the path a syscall takes from a wasm import to the
kernel, and the generator that keeps every binding of the ABI in sync. To make
an ABI change, follow [Changing the ABI](../workflows/abi-changes.md).

## Where this sits

A syscall leaves the guest as a typed import call, is decoded by the execution
layer (`wasix-exec`), passes through optional layers, and lands in the kernel;
the [overview](overview.md#layering) has the full picture. Of the crates in
`lib/wasix`, all but `codegen` use the wasm engine. Everything from the layers
down lives in the separate `wlk/` workspace, is plain Rust, and is tested
without wasm. See [Kernel](kernel.md) for the kernel itself and
[Execution](execution.md) for the engine side.

## Guest ABI

### Linux at the source level

The target triple is `wasm32-wasixv2` (`wasm32-unknown-wasixv2` in LLVM). At the
source level the target *is* Linux: its syscalls, flags and struct layouts are
Linux's, and the libc2 sysroot ships Linux's UAPI headers (`<linux/*.h>`,
`<asm/*.h>`, with `<asm/unistd.h>` giving the wasixv2 numbers). For this target
the wasix-org LLVM fork defines `__unix__`, `__wasix__`, `__wasixv2__` and,
from release 22.1.802 on, `__linux__` (plus `__linux`, and `linux` in GNU
modes), but neither `__wasi__` nor `__gnu_linux__`, since the libc is musl.
`__wasixv2__` lets code tell the target apart. There is no Rust toolchain for
`wasm32-wasixv2` yet.

Why: the ABI is Linux's syscall interface, so code written for Linux and musl
should build unchanged. Low-level code that cares about wasm (libc, language
runtimes) is still ported explicitly. For the same reason `uname` reports
`Linux` and release `7.2.0-wasixv2` (the Linux version of libc2's UAPI headers
plus a flavour suffix), so configure scripts take the Linux paths the program
was built for ([Kernel](kernel.md#tasks-and-processes)).

### Shape of the ABI

- **wasm32 only, ILP32.** `int`, `long` and pointers are 32 bits.
- **riscv32 is the reference, not a copy.** The syscall table is Linux's generic
  table in riscv32's shape: asm-generic errno values, signal numbers and flag
  bits, 64-bit `time_t` everywhere with no 32-bit-time variants, 64-bit `off_t`,
  and `statx` for metadata. riscv32's struct layouts are byte-identical to
  wasm32's. Where riscv32 only works around 32-bit registers, the import uses the
  64-bit form under riscv32's number: `lseek` takes and returns an `s64` (riscv32
  has only `llseek`), and `mmap` takes a byte offset (riscv32 has only `mmap2`).
  Arguments riscv32 splits into register pairs are one 64-bit parameter.
- **Page size** (`AT_PAGESZ`, `getpagesize`) is 64 KiB, the wasm page size.
- **Defined by WASIX**, because no Linux ABI defines them for wasm: the signal
  context (`ucontext_t`, `mcontext_t`), what `CLONE_SETTLS` sets, auxv hardware
  capability bits for wasm features, and `uname -m` reporting `wasm32`.
- **Function table indices 1 and 2 stay empty** (modules link with
  `--table-base=3`) because they are `SIG_IGN` and `SIG_HOLD`. The signal frame
  layout is documented on `signal-callback-register` in `ext.wit` and explained
  in [Execution](execution.md#signal-frames).

### Typed imports

Every syscall is its own typed wasm import in the single import module
`wasixv2`. Names are riscv32's syscall table names: kebab-case in WIT
(`clock-gettime64`, `exit-group`) and the snake form as the import
(`clock_gettime64`, `exit_group`).

Why typed imports rather than one `syscall(nr, ...)` entry point:

- A module built for a newer kernel fails at link time on an older one, instead
  of running until it reaches a missing syscall.
- The wasm validator checks argument types.
- There is no dispatch switch on a syscall number.

Further rules:

- **Full coverage.** The kernel exports the whole table. Syscalls it cannot
  support still link and return `ENOSYS`, as Linux does for compiled-out
  syscalls. Four riscv32 entries are omitted from the table entirely (two
  `sys_ni_syscall` stubs and the riscv-specific `riscv_hwprobe` and
  `riscv_flush_icache`); see `lib/wasix/codegen/wit/README.md`.
- **No optional imports.** libc follows a minimum-kernel policy, like glibc's:
  it imports a syscall only once the oldest supported kernel provides it, so
  there is no `ENOSYS` probing.
- **No version suffixes.** Linux never changes a syscall's signature; it adds a
  new syscall (`clone3`, `openat2`). Name plus signature is stable.
- **Multiplexed syscalls** (`ioctl`, `fcntl`, `prctl`, `futex`) keep their
  untyped argument; the kernel decodes it by op code.
- **Return values** are a Linux `long`: the value, or `-errno`.

### Wasm-specific extensions

Primitives that Linux does not need but wasm does are imports in the same
`wasixv2` module, defined in `lib/wasix/codegen/wit/ext.wit`. Their names never
collide with syscall names; the generator rejects collisions.

| Extension imports | Purpose |
| --- | --- |
| `startup_size`, `startup_get` | The initial process block Linux puts on a new process's stack (argv, envp, auxv) |
| `thread_spawn` | Start a thread on shared memory |
| `signal_callback_register` | Register the guest's signal trampoline |
| `call_dynamic`, `reflect_signature`, `closure_allocate`, `closure_prepare`, `closure_free` | Calls through function pointers of runtime-known type, and libffi-style closures |
| `stack_save`, `stack_restore` | `setjmp`/`longjmp` for the asyncify configuration |
| `context_create`, `context_switch`, `context_destroy` | Coroutine contexts (`<wasix/context.h>`; libc builds `makecontext` and `swapcontext` on them) |
| `dl_open`, `dl_sym`, `dl_close`, `dl_next_init` | Dynamic linking of side modules |

Extensions return the value or `-errno`, as syscalls do; a guest treats a result
in `[-4095, -1]` as an error. Two codes tell apart what a caller can do about a
missing feature:

| Code | Meaning |
| --- | --- |
| `ENOSYS` | This host does not implement the operation at all (the generated trait's default). |
| `EOPNOTSUPP` | Implemented, but unavailable for this image, engine or context: `stack_save` on a module without asyncify, `dl_*` on an image that is not dynamically linked, context operations on an engine without stack switching or a borrowed vfork instance. |

Handles follow one rule: releasing a handle that is unknown or already released
(`dl_close`, `closure_free`, `context_destroy`) fails with `EINVAL`. The v1
adapter keeps WASIX v1's idempotent behaviour where v1 had it. A buffer too small
for its result is `ERANGE`, as for `getcwd` (`startup_get`), and a string longer
than an import's documented limit is `ENAMETOOLONG` (`dl_open`, `dl_sym`).

The guest also *exports* functions the host calls into: `_start`,
`wasixv2_thread_start` and `wasixv2_vfork_return`, which a vfork parent resumes
through. They are part of the ABI as much as the imports, so they are declared in
WIT too: the `@guest-exports` interface `guest` in `ext.wit`, with the globals and
the table the host reads (`__stack_pointer`, `__tls_base`,
`__indirect_function_table`) and the `world wasixv2-program` that ties imports and
exports together. The host checks the type of every declared export the module has
when it binds an image (`lib/wasix/exec/src/exports.rs`, from generated
descriptors). A missing export fails only the use that needs it, before any side
effect: `_start` the process, `wasixv2_thread_start` a `thread_spawn`
(`EOPNOTSUPP`) and `wasixv2_vfork_return` a vfork (`EOPNOTSUPP`); the execution
layer tells the kernel which entries exist through `Caller::guest_entries`.
`__stack_pointer` is optional at initialization. Signal callback registration and thread
creation require it and fail with `EOPNOTSUPP` when it is absent; ordinary execution does
not. libc keeps running after failed signal registration and warns once when a real handler
is first installed (no warning for default/ignored dispositions or queries).
Function tables, dynamic linking and vfork are covered in [Execution](execution.md).

### Memory contracts and the ABI descriptor

Every custom memory layout the host and the guest share (the signal frame
`ucontext`/`mcontext`, the startup block's `auxv-entry`, `thread-start`,
`stack-snapshot`) is a WIT record with `@size`/`@align`, generated into Rust and C
and asserted on both sides; prose layouts are not allowed.

Such a contract can only change after the freeze if the module says which version it
speaks. That is the ABI descriptor, the custom section `wasixv2.abi` (record
`abi-descriptor`: `{u32 size; u32 version; u64 required; u64 optional}`, the
analogue of an ELF ABI note). A module without one speaks version 1, the frozen
baseline. The host refuses (as `ENOEXEC`, or no ABI for a main image) a module with
more than one such section, a section shorter than 24 bytes or than its `size`,
nonzero bytes past the fields it knows, an unknown `version` or an unknown
`required` bit, and ignores unknown `optional` bits
(`lib/wasix/exec/src/descriptor.rs`). Version 1 defines no `required` or `optional`
bits.

### Two namespaces

The ABI described here is the `wasixv2` namespace: wasm32, ILP32, riscv32-shaped.
A second namespace, `wasixv2_64` (wasm64, LP64, a 64-bit function table,
riscv64-shaped, its own WIT and libc target `wasm64-wasixv2`), is reserved and
specified in `docs/plans/2026-12-13-wasixv2-abi-review/proposal.md` §3, but stays a
draft until a host and libc implement it. The generator takes the namespace as a
parameter (import module, pointer width, libc arch directory, and the namespace the
WIT's `@size`/`@align` describe), so nothing in the frozen `wasixv2` blocks it. The
only commitments the two share are extension names and semantics, errno and flag
values and fixed-width records.

## The syscall trait

A syscall runs as: wasm import, decode the arguments, call a method on the
generated `Syscalls` trait (one method per syscall, in
`wlk/crates/syscalls/src/generated.rs`), pass through zero or more layers, reach
the kernel. Five rules keep that path Linux-exact.

1. **User memory is passed as references, not decoded.** Scalars are decoded
   eagerly. Buffers, strings and structs arrive as `UserPtr<T>`, `UserSlice<T>`
   or `UserCStr`, and the kernel copies them in and out on demand through the
   caller's `UserMemory`. This keeps Linux's error precedence (`read(-1, NULL,
   10)` is `EBADF`, not `EFAULT`) and allows partial results when a copy faults
   partway. `ioctl`, `futex`, `recvmsg`, `execve` and `select` could not be
   decoded ahead of time anyway.
2. **Flags stay raw bits.** Flag types are transparent newtypes such as
   `OpenFlags(u32)`, and validation is the kernel's job. Linux ignores unknown
   `open` flags but rejects them in `openat2`; a decoder must not be stricter
   than Linux.
3. **Methods return an immediate result or a local future, and restarting is
   part of the result.** Methods return `MaybeFuture<'a, SysResult<T>>`
   (`wlk/crates/syscalls/src/future.rs`). `MaybeFuture::Ready` avoids building a
   continuation for synchronous work; `MaybeFuture::Future` borrows the caller
   and may suspend. The futures are not `Send`, because the engine's async host
   calls are not. The error type `SysErr` (`result.rs`) is an errno, one of the
   restart kinds (`Restart`, `RestartNoIntr`, `RestartNoHand`, `RestartBlock`),
   or an internal marker that never reaches the guest as such
   (`NamespaceBoundary`, `NamespaceMutation`, `GuestUnwind`). Only the outermost
   glue turns a restart into a rerun or `EINTR`.
4. **Control flow goes through a return-to-guest interface, not the return
   value.** `exit`, `execve`, `clone`, `rt_sigreturn` and signal delivery record
   pending work on the task. On every return path (and at every preemption
   point) the execution layer asks the kernel through the `Control` trait
   (`wlk/crates/syscalls/src/control.rs`): `take_pending` yields a
   `GuestAction` (exit, start a thread, run a signal handler, ...), and a raised
   `WorkFlag` makes it await `Control::run_task_work` first. The execution layer
   then does the work: build a signal frame, swap the image, unwind.
5. **Everything is generated from one table** (see below).

Each method takes a concrete `&Caller` (`wlk/crates/syscalls/src/caller.rs`),
which borrows the calling task's id, its `UserMemory`, and optional engine
capabilities (dynamic linker, function operations) for exactly one invocation.
The kernel never retains an engine capability. Every generated method defaults
to `ENOSYS`, so an implementation (the kernel, a test double) provides only what
it supports.

The `Control` trait has supertraits for things the execution layer must report
or ask for (`AtomicWait`, `SharedMappings`, `ExitMm`, `CpuTime`, `GroupStop`,
`VforkWait`, `PidView`, `LoaderControl`). They are supertraits rather than
generated methods so that the generated `Layered` forwarding stays unchanged;
`Layered` forwards them by hand.

Name plus signature of an import is stable for guests. The Rust traits
(`Syscalls`, `Control` and its supertraits) are not: they change with the
generator and the kernel, and the WLK crates are not published.

### Layers

A layer sees every call as a value of the generated `Syscall` request enum and
implements `Layer<S>` (`call(caller, Syscall, next)`), returning a
`SyscallRet`. `Layered<L, S>` runs layer `L` in front of any `S: Syscalls` and
is itself a `Syscalls`, so layers compose as generics with static dispatch.
A layer that can be switched off at runtime is a disabled no-op, not a `dyn`
stack, which would box a future on every syscall. Generic layers such as
`Trace` depend only on `wlk-syscalls`, so they work over any
implementation, including test fakes.

The stack the facade builds is
`MachineSyscalls = Layered<SyscallEntry<Trace>, Kernel>` (`lib/wasix/runtime/src/lib.rs`):

- `SyscallEntry` (`wlk/crates/kernel/src/entry.rs`) is Linux's
  `syscall_trace_enter`: it makes the task current and applies seccomp and
  ptrace before the call. It is the kernel's own entry hook and works only in
  front of `Kernel`. It wraps the next layer instead of being stacked as
  one more `Layered`, because each `Layered` nests every call's future once more,
  which debug builds pay for in stack.
- `Trace` (`wlk/crates/trace`) emits one `tracing` event per call with its
  arguments and result.

### Recording, replay and checkpointing

The optional `wlk-record` layer records syscall entries and completions in
dispatch order, including restarts and cancellations. Wrap a syscall provider
with `Layered::new(Recorder::new(limits)?, provider)`. Use one recorder per
machine. The standard runtime does not enable recording by default.

Only scalar arguments are read, including pointers as numbers. To include
application data, call `layer.step(task, input, output, delta)` with the bytes
permitted for export. A full recorder leaves syscall results alone and fails
export. Wait until pending calls finish or are dropped before exporting.
Treat the tape as private. The versioned format checks SHA-256 for corruption.
It does not authenticate a sender. Apply byte and event limits on both sides.

For an authorized external tool, pass the task, tool name, canonical request
bytes and a lazy provider to `Recorder::external_lookup`. The recorder hashes
the request and stores the reply bytes. The provider is responsible for
permission checks and redaction. `BeforeCall` means it did not run. With
`AfterCall` the caller receives the actual reply even though the tape is full.
Never retry a side effect merely because recording failed.

`CallbackReplay::new` validates the tape. Call `start` with the original
task, tool and request, then `finish` with that entry index. Separate calls
allow overlapping work to complete in the original order. An unexpected event
leaves the cursor unchanged. Branches clone the cursor. Verify `is_finished`
before accepting a complete replay. This API replays the host subsequence
only. It has no live fallback. The byte-level interface is independent of a
language adapter, following the distinction between return, exception and
pending work in [Monty's suspension API](https://pydantic.dev/docs/monty/api/python/suspend_resume/).

A scalar log cannot replay arbitrary guest memory, restore a running process
or authorize host lookups. WASIX v2 has no checkpoint import. See
[Compatibility](compatibility.md#recording-snapshots-and-journals).

### Coordinating several environments

Use `wlk_checkpoint::Fleet::new` with a dedicated virtual switch and a fixed
list of environments. Execute each complete step through `Fleet::with`. Keep
timers, direct clients and asynchronous callbacks inside this admission rule.
No background operation may keep mutating a participant after its step ends.

Implement `Environment::state` for each paused world and provide an independent
`fork` for that state. Include the guest memory, globals, tables and mutable
host context that must rewind together. Keep stable kernel handles outside.
For example, the [engine integration test](../../../../benchmarks/omniworld/engine/tests/fleet.rs)
uses `WorldSlot::fork_cow` and remounts the current slot on each step.
A shallow clone of mutable memory would invalidate the checkpoint.

Call `checkpoint(queue_limit)` at a safe point. The switch checks the cumulative
network budget. Apply any guest memory budget in `fork`. A busy member or an
active step returns `Busy` immediately. Retry after all steps have ended.
`restore` prepares all replacements, validates the switch and installs them
before wakeups. A rejected fork or stale switch leaves the live group unchanged.
Discard the fleet after a panic. Images cannot move to another fleet, survive
a topology change or restore resources outside the supplied state.

## Canonical WIT and the generator

`lib/wasix/codegen` (package `wasix-codegen`) defines the ABI. It is a member of
the root workspace.

| Path | Contents |
| --- | --- |
| `wit/types.wit` | Scalar and pointer aliases, kernel structs and unions, constant families |
| `wit/syscalls.wit` | One function per riscv32 syscall, with its number (`@nr`) |
| `wit/ext.wit` | The wasm-specific extensions |
| `wit/README.md` | Naming conventions and every annotation the generator understands |
| `src/` | The generator: parser, layout computation, Rust and C emitters, and a CLI (`src/main.rs`) |
| `tests/` | Golden tests, including a snapshot of the C glue for the real ABI |
| `compat-libc/` | Hand-written `<wasix/...>` context and function headers and wrappers for consumers outside libc2 |

The WIT files are the source of truth and are edited by hand. They are read with
`wit-parser` only; nothing uses the component model. WIT was chosen as a typed,
versionable format with an existing parser. Annotations in doc comments
(`@nr`, `@c`, `@size`, `@align`, `@slice`, `@returns`, `@noreturn`, ...) carry
what WIT cannot express: syscall numbers, C names and types, riscv32 layouts,
and how the Rust trait should type a parameter. The generator computes every
record's C layout and checks it against `@size` and `@align`; the definitions
were cross-checked against clang layout dumps of the Linux UAPI headers and
musl's riscv32 headers.

### What is generated where

| Output | Path | Generator entry | Contents |
| --- | --- | --- | --- |
| ABI types | `wlk/crates/abi/src/generated.rs` | `generate_abi` | Constants, errno values, flags, struct layouts |
| Syscall trait | `wlk/crates/syscalls/src/generated.rs` | `generate_syscalls` | `Syscalls`, the `Syscall` request enum, `SyscallRet`, `Layer`, `Layered` |
| Import shims | `lib/wasix/exec/src/generated.rs` | `generate_exec` | Wasm import functions and argument decoders over `Syscalls` |
| Guest C glue | `guest/libc/arch/wasm32/bits/syscall.h.in` | `generate_c` | `SYS_*` / `__NR_*` numbers |
| | `guest/libc/arch/wasm32/wasixv2_ext.h` | | Extension imports, the records and constants defined in `ext.wit`, guest export types |
| | `guest/libc/arch/wasm32/wasixv2_syscalls.h` | | Typed import declarations and the per-number dispatch arms `syscall_arch.h` uses |
| | `guest/libc/src/internal/wasm32/wasixv2_dyn.c` | | Dispatch for syscall numbers known only at run time (`syscall()`, setxid) |
| | `guest/libc/src/internal/wasm32/wasixv2_asserts.c` | | Compile-time layout and constant checks against musl's headers |

The `ext.wit` extensions are generated for libc too, into
`guest/libc/arch/wasm32/wasixv2_ext.h`, with the types defined in `ext.wit` itself
(records as `struct __wasixv2_*` with layout asserts, constants as `#define`s).
Types libc already has from musl or Linux stay in `types.wit` and are only asserted.

Each generated Rust file starts with a header naming its WIT source
(`// @generated by wasix-codegen from `lib/wasix/codegen/wit`. DO NOT EDIT.`),
which the drift checks use to regenerate it.

Generated code is committed, not produced at build time: diffs are reviewable,
IDE navigation works, and builds pay nothing. CI regenerates it and fails on
any difference.

### Drift checks

| Check | Command | What it compares |
| --- | --- | --- |
| Rust bindings | `cargo test -p wasix-exec --test generated` | The three generated Rust files against fresh output (`lib/wasix/exec/tests/generated.rs`) |
| Guest C glue | `cargo test -p wasix-codegen --test guest_libc --locked` | The five `guest/libc` files, the extension header included (`lib/wasix/codegen/tests/guest_libc.rs`) |
| Generator goldens | `cargo test -p wasix-codegen --test generated` | A fixture WIT's Rust and C output, the real ABI's C output (`tests/golden/wasixv2_c`), and `compat-libc` against `ext.wit` |

Because the kernel bindings, the import shims and the libc glue are generated
from one source and checked in one repository, an ABI change lands as one
commit. [Changing the ABI](../workflows/abi-changes.md) has the procedure, the
bless variables and where CI runs each check.

## Guest libc

`guest/libc` is libc2, a fork of musl with a `wasm32` port for wasixv2, tracked
as plain source (`guest/libc/SOURCE.md` records the import). It holds the libc
side of the ABI: the generated glue above, hand-written wrappers that call the
typed imports, and the sysroot builder (`guest/libc/wasixv2/`). Its own
`guest/libc/wasixv2/README.md` describes the port and the sysroots.

musl makes syscalls through `__syscall(nr, ...)`. In libc2,
`arch/wasm32/syscall_arch.h` turns a call with a constant number into a call of
that syscall's typed import (through the arms in `wasixv2_syscalls.h`), so most
of musl builds unchanged. A call with a non-constant number does not compile;
the few call sites that need one (`syscall()`, setxid) call `__syscall_dyn` in
`wasixv2_dyn.c` explicitly, which is linked only into programs that need it
because it references every import. libc calls an import directly
where it needs a 64-bit value that musl would pass in one 32-bit slot.

wasix-libc's `<wasix/...>` headers and function names for contexts, dynamic
calls, closures and reflection are kept, for source compatibility with WASIX v1
programs, as standalone sources in `lib/wasix/codegen/compat-libc` that a
program compiles and links alongside its libc; its tests keep its import
declarations in step with `ext.wit`.

Three build configurations exist, each with its own sysroot: exception handling
(the default, `sysroot-wasixv2`), exception handling plus PIC for dynamic
linking (`sysroot-wasixv2-ehpic`, built with `build-sysroot.sh --config ehpic`),
and asyncify (`WASIXCC_WASM_EXCEPTIONS=no`, `sysroot-wasixv2-asyncify`). Fork
needs asyncify to capture the stack, and that configuration drops wasm
exceptions because asyncify cannot instrument them. See
[Build](../workflows/build.md#guest-libc-sysroots) for building the sysroots.

`guest/libc` is the copy of libc2 that matches the ABI in this repository;
other users of wasix-org/libc2 need a revision with the same ABI.
