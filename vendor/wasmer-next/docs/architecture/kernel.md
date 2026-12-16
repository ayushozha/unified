# The WASIX kernel (WLK)

The Wasmer Lightweight Kernel is the engine-independent kernel behind WASIX v2. It
implements the Linux syscall interface for wasm32 guests: processes, threads,
signals, credentials, namespaces, memory, IPC, terminals, files and sockets. It
lives in the separate `wlk/` Cargo workspace
([overview](overview.md#the-sealed-kernel-workspace)), mainly in
`wlk/crates/kernel` (`wlk-kernel`).

This document describes the kernel's model. For the path a syscall takes to get
here, see [ABI and code generation](abi-and-codegen.md); for how guest code runs
on the engine, see [Execution](execution.md); for the VFS and the network, see
[Filesystems](filesystems.md) and [Networking](networking.md).

## Principles

- **Linux is the compatibility target.** A program built for wasm32 should observe
  what it would on Linux: syscall semantics, errno values and their precedence,
  struct layouts, `/proc`, signals, process trees and terminals. The kernel
  follows Linux's code closely and its doc comments cite the Linux source file
  they follow (`kernel/signal.c`, `fs/eventpoll.c`, `mm/mlock.c`, ...). Linux is
  a source of semantics and ideas, not of naming or structure: crates and types
  use their own names.
- **No wasm engine, no async runtime.** The kernel is plain async Rust. It never
  names wasmer, tokio or the browser. It reaches the host only through
  `wlk_host::Host` and `Executor` ([Host](host.md)) (clocks, timers, entropy, shared memory
  objects, spawning), the VFS driver traits and the network backend traits. This
  lets one host process run many isolated machines, and lets the kernel be
  tested from plain Rust: `wlk/crates/kernel/src/tests.rs` and
  `wlk/crates/kernel/src/tests/` drive it with an in-memory `UserMemory` and a
  test host, with no wasm involved.
- **The kernel knows no concrete driver.** It depends on `wlk-vfs` and
  `wlk-vnet`, never on `vfs-mem`, `vfs-host` or a network backend (those
  appear only as dev-dependencies of its tests). Embedders hand drivers in.
- **Everything observable is kernel state.** Credentials are checked by the
  kernel, never by the host. The line discipline, job control and `/proc` are
  the kernel's. The host provides raw bytes, time and memory.

The kernel's entry point is `wlk_kernel::Kernel`, which implements the
generated `wlk_syscalls::Syscalls` trait (one method per syscall) and the
return-to-guest `Control` trait. Syscalls it does not implement fall through to
the trait's default, `ENOSYS`, as on a Linux kernel built without them.

## Source map

The kernel's modules are named after the Linux subsystem they follow. Each
module's doc comment names its Linux counterpart.

| Area | Files in `wlk/crates/kernel/src/` |
| --- | --- |
| Tasks, processes, exec, exit | `process.rs`, `thread.rs`, `pid.rs`, `startup.rs`, `loader.rs`, `work.rs` |
| Credentials and security | `cred.rs`, `uidgid.rs`, `ident.rs`, `userns.rs`, `keys.rs`, `landlock.rs`, `lsm.rs`, `seccomp.rs`, `seccomp/`, `yama.rs`, `ptrace.rs` |
| Resource limits | `resource.rs` |
| Signals and restarts | `signal.rs`, `signalfd.rs`, `restart.rs`, `fasync.rs` |
| Scheduling, time, timers | `sched.rs`, `rseq.rs`, `cputime.rs`, `time.rs`, `timekeeping.rs`, `ntp.rs`, `timer.rs`, `posix_timer.rs`, `timerfd.rs` |
| Futexes | `futex.rs`, `futex/` |
| Memory | `mm.rs`, `mm/` (`shared.rs`, `retained.rs`, `mseal.rs`, `process_vm.rs`, `cachestat.rs`), `memfd.rs` |
| Namespaces and cgroups | `ns.rs`, `nsfs.rs`, `cgroup/` |
| IPC | `ipc/` (SysV semaphores, messages, shared memory; POSIX message queues), `pipe.rs`, `eventfd.rs`, `unix.rs`, `unix/` |
| Readiness and async I/O | `poll.rs`, `epoll.rs`, `aio.rs`, `io_uring/` |
| Files | `file.rs`, `fs/` (syscall side of the VFS), `descriptors.rs`, `ioctl.rs`, `chrdev.rs`, `pseudo.rs`, `fuse/`, `watch_queue.rs` |
| Terminals | `tty/` (`ldisc.rs`, `pty.rs`, `devpts.rs`, `console.rs`, `jobctl.rs`), `stdio.rs` |
| Sockets | `socket.rs`, `net.rs`, `net/`, `netlink.rs`, `netlink/`, `devinet.rs` |
| Pseudo filesystems and tunables | `procfs/`, `sysfs.rs`, `sysctl.rs` |
| Machine-wide services | `printk.rs`, `acct.rs`, `coredump.rs`, `reboot.rs`, `taint.rs`, `binfmt_misc.rs`, `command/` |
| Syscall entry | `entry.rs` (`SyscallEntry`: seccomp and ptrace in front of the kernel) |

## Tasks and processes

Every thread is a task. A task holds shared references to resource groups, and
`clone` flags decide which groups a child shares and which it copies: the
address space, the descriptor table, the filesystem context (cwd, root, umask),
the signal handlers and the thread group. A process is a thread group. Fork,
vfork and thread creation are one operation with different flags.

The process tree follows Linux: parent and child links, sessions, process
groups and controlling terminals; zombies and reaping; the `wait` family;
pidfds, which report a process's ids, credentials, cgroup and, once reaped, its
wait status (`PIDFD_GET_INFO`). Pids are allocated per pid namespace, with
reuse.

**Init.** With `Kernel::with_init`, the kernel boots its own init as pid 1, and
every program the embedder starts is its child, as on Linux. The `wasix-runtime`
facade boots with init unless told not to (`wasmer run --no-init`). Init runs no guest
code. It ignores `SIGCHLD`, so orphans handed to it are reaped as they exit
(`forget_original_parent`), and no signal it has no handler for reaches it,
`SIGKILL` included (`SIGNAL_UNKILLABLE`). It is never killed or waited for when
the machine shuts down. Without it, programs start as pid 1 with no parent, and
orphans are reaped as they exit.

**Scheduling attributes** (policy, priority, nice, utilization clamps, CPU
affinity, timer slack, name) are per task and follow `kernel/sched/syscalls.c`:
the same validation, capability and rlimit checks, deadline admission,
`SCHED_RESET_ON_FORK`, and inheritance across clone and `execve`. The host
schedules guest threads, so policy, priority and affinity are advisory and
real-time policies give no real-time guarantee. Timer slack sets the expiry
range of kernel waits.

**Identity.** By default `uname` reports `Linux`, release `7.2.0-wasixv2` (the
Linux version of the UAPI headers libc2 ships, with a flavour suffix), version
`#1 SMP wasixv2 2.0.0` and machine `wasm32` (`ident.rs`); embedders can change
them through `Uname` (`wasmer run --uname-*`). Programs are built
against Linux headers with `__linux__` defined, so a Linux system name and
release send configure scripts and feature probes down the paths the program
was built for. Unimplemented interfaces answer `ENOSYS`, as on a Linux built
without them.

## Credentials

Credentials are immutable snapshots per task (`Arc<Cred>`, `cred.rs`), shared
until a task commits a replacement. Raw set-id calls change only the calling
task; libc broadcasts them to the thread group, as glibc and musl do on Linux.
Fork and clone inherit the caller's credentials, and a non-leader `execve`
carries its credentials into the surviving leader. A released task keeps its
final snapshot until it is reaped (`put_task_struct`, `exit_creds`).

The model has real, effective, saved and filesystem uids and gids,
supplementary groups and capabilities. Every id the kernel stores or compares
is a kernel id (`Kuid`, `Kgid`, `uidgid.rs`): what the initial user namespace
sees. Credentials name the user namespace their ids are seen through and their
capabilities count in. Ids are translated only where they cross the syscall or
`/proc` boundary: `UserNs::make_kuid` on the way in (`EINVAL` where unmapped),
`UserNs::munged_uid` (Linux's `from_kuid_munged`) on the way out (65534 where
unmapped), each reader seeing ids
through its own namespace.

Landlock domains and keyring references belong to the credential snapshot. A
Landlock restriction applies to the caller unless `LANDLOCK_RESTRICT_SELF_TSYNC`
copies it to the thread group. Thread, process and session keyrings follow
Linux's inheritance rules across clone, fork, exec and `KEYCTL_JOIN_SESSION_KEYRING`.

## Signals

- **State.** Pending sets per task and per thread group, masks, dispositions,
  `sigaltstack`, and queued real-time signals counted per user against
  `RLIMIT_SIGPENDING`. Dispositions are a table of their own (`sighand_struct`),
  shared by `CLONE_SIGHAND` until an `execve` gives the process a copy.
- **Delivery.** Signals are delivered on the return-to-guest path, by the task
  the signal is waiting for (`TIF_SIGPENDING`): a thread-directed signal's
  target, or the one task `complete_signal` picks for a group signal. Other
  tasks neither leave their waits nor take it. The kernel only records pending
  work; the execution layer builds the signal frame (see
  [Execution](execution.md#signal-frames)).
- **Job control** follows `kernel/signal.c`. A stop signal's default action stops
  every task of the thread group on its way back to the guest, where it waits
  until `SIGCONT`, `SIGKILL`, an exit or an `execve`. The parent learns of stops
  and continues through `SIGCHLD` (unless `SA_NOCLDSTOP`) and `waitid`'s
  `WSTOPPED` and `WCONTINUED`. Orphaned process groups ignore `SIGTSTP`,
  `SIGTTIN` and `SIGTTOU`, and a group orphaned with a stopped member gets
  `SIGHUP` and `SIGCONT`.
- **Restarts.** A call interrupted by a signal returns one of the restart kinds
  of `SysErr` (`Restart`, `RestartNoIntr`, `RestartNoHand`, `RestartBlock`),
  mirroring `ERESTARTSYS`, `ERESTARTNOINTR`, `ERESTARTNOHAND` and
  `ERESTART_RESTARTBLOCK`. Only the outermost glue turns a restart into a rerun
  or `EINTR`, following `SA_RESTART` and `restart_syscall` (`restart.rs`).
  `RestartNoIntr` exists because PI futex waits (and the kernel's futex-backed
  atomic wait) must never fail with `EINTR`.

## Waiting, futexes and time

Readiness lives in its own crate, `wlk-wait`, which depends only on
`wlk-abi`, so the VFS, the network and the kernel can all build on it. It is
the counterpart of Linux's `wait_queue_head_t`, `poll_table` and `__poll_t`:

- `PollMask` holds the `EPOLL*` bits (equal to the `POLL*` bits on the generic
  architecture).
- `WaitQueue` is owned by an object, which calls `wake(events)` whenever its
  state changes, from any thread. Exclusive entries queue last and a wake stops
  at the first exclusive entry that takes it. Entries run under the queue's
  lock, so an entry whose registration was dropped never runs again.
- `Pollable::poll(Option<&mut PollTable>)` is Linux's `f_op->poll`: it registers
  on the object's queues and returns the current mask without blocking.
- Waiting goes through Rust wakers, so it works on any executor. `Waiter` is one
  task's entry and can sit on many queues; `PollWaiter` is `poll_wqueues`.
  `wait_event`, `wait_event_timeout` and `wait_event_exclusive` are
  cancellation-safe (an exclusive wakeup a cancelled waiter took is passed on),
  and take an `Interrupt` hook, the kernel's `signal_pending`.

**Futexes** (`futex.rs`) are keyed as `get_futex_key` keys them: by address space
and address, so every task on one memory (threads, a vfork child) meets on
them; or, in a mapped shared object and without `FUTEX_PRIVATE_FLAG`, by object
and offset, so separate processes meet there too. Outside a mapped shared
object, a shared futex is keyed like a private one, where Linux keeps them apart
(`FUT_OFF_MMSHARED`). Waiters sit on a fixed table
of hash buckets, each with its own lock (`futex_hash_bucket`, `futex_q`).

Wasm's `memory.atomic.wait32`, `wait64` and `notify` instructions do not reach
these queues: they wait in the engine's own queue, which the kernel cannot see,
so a signal, a kill or `FUTEX_WAKE` does not end such a wait. libc2 waits
through the `futex` syscall instead. The kernel implements a futex-backed atomic
wait (the `AtomicWait` part of `Control`), but no import calls it; see
[Execution](execution.md#atomic-waits).

**Clocks and timers.** Interval, POSIX and fd-based timers are all driven by host
timers through one kernel timer queue (`timer.rs`, after hrtimers), never by
polling.

- **The machine's clock.** `timekeeping.rs` and `ntp.rs` keep the wall clock as
  the host's plus an offset. `clock_settime`, `adjtimex` and the NTP discipline
  move only that offset, never the host's clock. Setting the clock runs
  `clock_was_set`: realtime timers move or fire, and `TFD_TIMER_CANCEL_ON_SET`
  timers cancel; slews do neither.
- **Time namespaces** offset `CLOCK_MONOTONIC` and `CLOCK_BOOTTIME`; absolute
  times are converted to the host's at the syscall (`timens_ktime_to_host`).
- **Timer slack.** Kernel waits sleep through `Host::sleep_until_range`.
  Nanosleep and plain futex waits add the task's timer slack
  (`PR_SET_TIMERSLACK`). Poll, select and epoll add `select_estimate_accuracy`'s
  slack, which depends on the nice value, is capped at 100 ms and is zero for
  real-time tasks. PI futex waits, futex2 waits, alarms and interval, POSIX and
  fd timers keep exact deadlines.

## Namespaces

Mount, pid, network, UTS, IPC, cgroup, time and user namespaces (`ns.rs`). Every
namespace is owned by a user namespace, and acting on it takes the capability
over its owner (`ns_capable`): the creator of a user namespace holds every
capability in it and in what it owns, and none outside. Any process may create
a user namespace (bounded by `/proc/sys/user/max_*_namespaces`) and write its id
maps once through `/proc/<pid>/uid_map`, `gid_map` and `setgroups` under Linux's
rules. Capabilities that reach beyond any namespace (devices, hard limits,
`mlock`, `TIOCSTI`, machine tunables) count only in the initial namespace
(`capable`).

## Open files

Open objects follow Linux's three-level split:

1. A **descriptor** is a table slot plus close-on-exec.
2. An **open file** holds the offset and status flags and is shared by `dup` and
   `fork`. A call that reads and then moves the offset holds the open file's
   position lock throughout (`f_pos_lock`), so threads sharing it never use one
   offset twice.
3. The **object** behind it (an inode, socket, pipe or event source) implements
   `FileObject` (`file.rs`).

Every open file has a path: pipes, sockets and anonymous files get inodes on
internal mounts (`pseudo.rs`). `fstat`, `/proc/<pid>/fd` names, fd-based
metadata calls and reopening a pipe through `/proc/self/fd/N` follow from
Linux's `f_path` with no per-object special cases.

`FileObject` extends `Pollable` with:

- `read` and `write`, which take an `Io` holding the open file's flags as the
  call began plus the interrupt hook. They block asynchronously unless
  `O_NONBLOCK` is set.
- `read_to` (`read_iter`): streams (pipes, FIFOs, host stdin, Unix and TCP
  stream sockets) look at their data under a per-object I/O lock, copy it out,
  and consume it only once the copy succeeded, so a read whose buffer faults
  fails with `EFAULT` and leaves the data queued, as on Linux. Other objects
  (eventfd, timerfd, signalfd, inotify, datagram sockets) consume first and lose
  what a fault kept from the reader, as on Linux.
- `ioctl`, defaulting to `ENOTTY`. The kernel handles `FIOCLEX`, `FIONCLEX`,
  `FIONBIO`, `FIONREAD` on regular files, and the clone/dedupe ioctls (which
  fail with `EOPNOTSUPP`: no filesystem here shares extents) before calling the
  object.
- `fills_reads`, for objects whose reads fill the buffer (the memory and random
  devices); the kernel reads them in steps until the buffer is full, stopping
  early at a signal.

Dropping the object is Linux's `release`.

## Memory

`mm.rs` and `mm/` manage the guest's linear memory: `brk`, anonymous `mmap`,
private and shared file mappings, SysV segment attachments, `mremap`,
`mprotect`, `madvise`, `mlock` and `mseal`. Wasm linear memory has no MMU, so the
kernel keeps the address-space metadata (`Mm`: a page map, protections, VMAs)
while the guest's own loads and stores reach every byte. Executable mappings
are refused: wasm cannot run code generated at run time. Memory is not
committed: the `vm.overcommit_*` tunables exist and set `CommitLimit` but refuse
nothing.

### Layout and placement

`UserMemory::layout` optionally supplies the image's data bounds, the initial
program break, the linear memory's maximum and execution-owned reservations
(asyncify unwind buffers). With a layout, `brk` grows above the image and
automatic `mmap` placement takes the lowest free run above a gap reserved for
`brk` growth (the initial `RLIMIT_DATA` allowance less data and BSS, capped at
64 MiB and one eighth of maximum memory, plus the guard page `sys_brk` requires).

This deliberately differs from Linux's top-down `arch_pick_mmap_layout`. Linux's
high mappings cost nothing in sparse virtual memory, whereas wasm linear memory
grows upward through every byte below its highest allocation: a top-down
mapping would materialize almost 4 GiB for one small allocation. Explicit
addresses still follow the fixed and hint rules. Without a layout, the kernel
hands out pages above everything initially in memory.

`munmap` returns pages for reuse and zeroes them by dropping them where the
memory can (`UserMemory::zero_pages`), so untouched pages take no host memory.
Memory reports (`VmSize`, `VmData`, `statm`, `sysinfo`, `/proc/meminfo`,
resource usage) count mapped pages, not the linear span, following
`fs/proc/task_mmu.c`.

### Shared and file mappings

Wasm cannot make a page of linear memory alias another module's memory or
appear at two addresses, but the host can: every linear memory is one host
mapping reserved to its maximum that never moves (the engine's static memory
style), so the execution layer can replace a range of it with a `MAP_SHARED`
mapping of a host object (`wlk-pages`). Where the host has such objects
(`Host::shared_pages`: a memfd on Linux, an unlinked `shm_open` object on macOS)
and the memory can place them (`UserMemory::map_shared`: the engine's sys
backend on Unix), shared memory is real shared pages. Everywhere else it is a
copy kept coherent at defined points (`mm/shared.rs`).

- **Objects.** `MAP_SHARED | MAP_ANONYMOUS` memory gets an object of its own
  (`shmem_zero_setup`), each SysV segment is one, and on Linux hosts so is each
  regular file of the memfd and `/dev/shm` tmpfs (`MemFs::with_shared_pages`), as
  Linux's tmpfs keeps files in shmem. (A macOS object's size can be set only
  once, so files cannot grow there.) Every mapping of the object, in any process, shows the
  same pages, and `read`/`write` on such a file reach them too. A fork child maps
  the same objects at the same ranges (`SharedMappings`).
- **Read-only views.** A mapping that may never be written (`SHM_RDONLY`, a file
  not open for writing, a write-sealed memfd) is mapped read-only on the host. A
  guest store there traps with `SIGSEGV`, a syscall that would store there gets
  `EFAULT`, and `mprotect(PROT_WRITE)` over it fails with `EACCES`. Every other
  range is read-write whatever its protection.
- **Object length.** A file object's length is a high-water mark of the file's
  size and every mapping's end and never shrinks, so no host access past the
  object can raise `SIGBUS`. `ftruncate` under a mapping punches out pages past
  the new size instead, so a mapping past end-of-file reads zeroes where Linux
  raises `SIGBUS`. A writable shared mapping of a memfd makes `F_SEAL_WRITE`
  fail with `EBUSY` in every process.
- **Private file mappings** are filled from the file when made (and again for
  pages `mremap` adds or `MADV_DONTNEED` drops). They never see later changes to
  the file, which Linux leaves unspecified for pages the mapping did not write.
- **Shared mappings kept as copies** (other files, and segments where the host or
  memory cannot place shared pages: Windows, the JavaScript backend, the kernel's
  tests) keep a shadow of the object's bytes as of the last synchronisation.
  Synchronising writes back each byte the memory changed since, then copies in
  each byte the object changed; the object wins where both changed a byte.
  A shared file mapping synchronises on `msync`, `MADV_DONTNEED`, around every
  data syscall the same process makes on the file, on `munmap`, `mremap` and
  `MAP_FIXED` over it, and when the address space ends. A copied segment
  attachment also synchronises around `semop` and message send and receive, so
  data handed over under a semaphore or with a message arrives as on Linux.
- **Mapped-file timestamps.** `msync` and unmapping mark a shared file's `mtime`
  and `ctime` if the mapping has been writable since the last mark. The kernel
  cannot see guest stores, so it marks conservatively.
- **Cross-process access.** The kernel reaches another process's memory (for
  `process_vm_readv`, io_uring, retained pages) through a `Send + Sync` handle
  the execution layer attaches per shared memory (`SharedMappings::attach_memory`),
  because the engine's `Store` is not `Send`.

### Page protection

Wasm has no MMU, so the guest's own loads and stores reach every page whatever
`mmap` and `mprotect` said. The kernel's copies do not: every copy a syscall
makes from or to guest memory honours the address space's page map, as Linux's
`copy_from_user` and `copy_to_user` fault on unmapped or protected pages. A
syscall with a bad pointer therefore fails with `EFAULT`, with each call's usual
partial-copy behaviour.

- **The rule.** A nonempty copy fails with `EFAULT` when it touches the low
  guard, reads or writes a page the address space marks unmapped (pages handed
  out and taken back by `munmap`, a shrunk `brk`, or the gap a `MAP_FIXED` past
  the end of memory leaves) or `PROT_NONE`, or writes a page without
  `PROT_WRITE`. `PROT_WRITE` implies read, as on x86 and arm64. Memory the kernel
  never handed out (the image's data and stack, memory the guest grew itself
  with `memory.grow`) counts as readable and writable.
- **Where.** `Mm` publishes its restricted ranges, lowest first, in a `PageAccess`
  whenever the map changes. The execution layer takes the `PageAccess` of the
  task an instance runs as (`SharedMappings::page_access`) and every
  `UserMemory::read`, `write` and futex compare-exchange checks it first. With
  nothing restricted the check is one atomic load.
- **The kernel's own access.** Filling a new file mapping, synchronising copied
  mappings and moving pages for `mremap` use `UserMemory::force_read` and
  `force_write` (Linux's `FOLL_FORCE`), which ignore protections but still
  fault outside the memory, and whose writes still never touch the low guard or
  read-only shared views. Forced access is never used for syscall arguments.
- **Inheritance.** A fork child starts with its parent's protections
  (`dup_mmap`); threads and a vfork child share them; `execve` starts with none.

### Guard page at address 0

The engine checks memory accesses only against the end of linear memory, so
address 0 is ordinary memory and a null dereference would silently read or
write whatever lives there. The execution layer therefore protects the first
64 KiB (`LOW_GUARD` in `lib/wasix/exec/src/memory.rs`; Linux's `mmap_min_addr`
on x86 and arm64) **read-only** on the host.

- **When.** On Unix hosts, when the ABI opts in (`Abi::low_guard`, true only for
  `wasixv2`) and the module has lld's `--stack-first` layout with room to spare:
  `__stack_pointer` at or below `__data_end` and at 128 KiB or above. The guard is
  then the bottom of the main stack, reached only by a stack about to overflow.
  wasixcc and Rust's `wasm32-wasixv2` link that way. WASIX v1 modules, side
  modules and data-first modules run without the guard: v1 programs are often
  stack-first too, but v1 never promised low addresses stay unused.
- **Why reads stay allowed.** clang's wasm32 backend passes a null `va_list`
  buffer to a variadic call that has no variadic arguments
  (`WebAssemblyISelLowering.cpp`, `LowerCall`), and musl reads `va_arg`
  regardless (`fcntl(fd, F_GETFD)`, `posix_spawn`'s `__clone`, `popen`, `ioctl`,
  `semctl`, `prctl`, `syscall`, `mremap` without a new address). An inaccessible
  guard would kill each of these.
- **What the guest sees.** A store into the guard traps and kills the process
  with `SIGSEGV`; a load reads zeroes. Kernel copies in either direction fail
  with `EFAULT` there, so both `read(fd, NULL, n)` and `write(fd, NULL, n)`
  fault. `mprotect` there fails with `ENOMEM`. Futex operations that read or
  change a word there, or need a shared key, fail with `EFAULT`
  (`UserMemory::low_guard`); a private `FUTEX_WAKE` there wakes nobody.
  `MAP_FIXED` and `MREMAP_FIXED` below 64 KiB are `EPERM` for every process, and
  `/proc/sys/vm/mmap_min_addr` reads 65536. Fork children and threads get the
  same guard.
- **What the host does.** Every host write to guest memory goes through one
  checked path that faults in the guard and in read-only shared views.
- **Not covered.** Bulk memory instructions (`memory.copy`, `memory.fill`,
  `memory.init`) that write the guard trap inside the engine's libcall, reported
  as the same out-of-bounds trap. Hosts without `mprotect` (Windows) run without
  the guard. Null *loads* are never caught.

### Locked memory

Memory is never paged out, so `mlock`, `mlock2`, `mlockall` and `MAP_LOCKED`
only account: pages are marked `VM_LOCKED`, `locked_vm` counts them against
`RLIMIT_MEMLOCK` as `mm/mlock.c` does, and `/proc/<pid>/status` shows `VmLck`.

The image reserves its whole main stack up front (8 MiB with wasixcc), whereas
Linux's stack area starts as the arguments plus 128 KiB and grows as the stack
is used. Counting the reservation would make `mlockall(MCL_CURRENT)` fail under
the default 8 MiB limit for every program. So the address space keeps a stack
area inside the reservation (the execution layer reports the main stack from
`__stack_pointer` and `__data_end` through `UserMemory::main_stack`) that starts
128 KiB below the top and grows down to every stack pointer a lock call sees,
never back. Pages below it are not in any area: `total_vm` leaves them out,
`MCL_CURRENT` does not lock them, and `mlock` over them fails with `ENOMEM`.
The guest's own stack use is invisible to the kernel, so a program that
recursed deeply and returned before `mlockall` is charged less than on Linux.

## IPC

- **SysV IPC and POSIX message queues** (`ipc/`) live entirely in the kernel, so
  they work between any processes of the machine: keys and `IPC_PRIVATE`, ids of
  `seq * 32768 + index`, `ipc_perm` checks, the `IPC_*` and `*_STAT`/`*_INFO`
  commands with Linux's limits, all-or-nothing `semop` with `SEM_UNDO` applied
  at exit, and `msgrcv`'s type selection. POSIX queues are open files on a
  per-IPC-namespace `mqueue` filesystem (`ipc/mqueuefs.rs`) that `mount -t mqueue`
  exposes. `mq_notify` delivers `SIGEV_SIGNAL`, and `SIGEV_THREAD` through
  musl's netlink cookie. A `CLONE_NEWIPC` namespace starts empty.
- **Pipes and splice.** A pipe holds bytes rather than page buffers (`pipe.rs`),
  so `splice`, `tee` and `vmsplice` (`fs/splice.rs`) copy where Linux moves or
  lends pages, with Linux's results. Consumers wait without a lock and then hold
  the pipe's I/O lock (`pipe->mutex`) until they consumed what they took;
  producers reserve room first and fill it once their input is read. Pipe to
  pipe, both states are locked in address order (`pipe_double_lock`).
  `SPLICE_F_MOVE` and `SPLICE_F_GIFT` are ignored, as Linux may.
- **Event descriptors:** eventfd, signalfd, timerfd, pidfd, inotify and fanotify,
  watch queues, and Unix sockets (`unix.rs`, with descriptor-passing garbage
  collection in `unix/gc.rs`).

## Readiness: poll, select and epoll

These follow `fs/select.c` and `fs/eventpoll.c` (`poll.rs`, `epoll.rs`).

- `poll` and `select` register on the first pass only, report `POLLNVAL` for
  closed descriptors (`select` returns `EBADF`), always report `POLLERR` and
  `POLLHUP`, write the remaining time back, and restore the temporary signal
  mask on return.
- An epoll item is keyed by (open file, descriptor) and goes away when the open
  file's last reference does, not when one duplicate closes. Items wake the
  epoll from their queue callback; `epoll_wait` re-polls ready items, requeues
  level-triggered ones and disarms one-shot ones. Epolls nest up to
  `EP_MAX_NESTS`, and a loop is `ELOOP`. `epoll_wait` is never restarted.
- Inode-backed open files poll as `DEFAULT_POLLMASK` and are `EPERM` for epoll.

## Asynchronous I/O

Linux AIO (`aio.rs`) and io_uring (`io_uring/`) keep their rings in host shared
pages (`Host::shared_pages`) that the guest maps (`io_setup` maps an AIO ring
itself; io_uring rings are mapped with `mmap` at `IORING_OFF_*` through
`FileObject::mmap_pages`) and the kernel reads and writes from any thread. A
host or memory without shared pages has neither (`ENOMEM`).

- **No thread pool.** AIO requests run to completion in `io_submit`, as Linux's
  buffered AIO does. io_uring issues each request in `io_uring_enter` without
  letting it block; a request on a pollable file that would block is armed on
  the file's wait queues (the poll-arm path), and its wakeup makes it task work.
- **Task work** follows `kernel/task_work.c`. The execution layer checks the
  task's `WorkFlag` on every syscall return and preemption point and, when it is
  raised, awaits `Control::run_task_work` before delivering signals. Raising
  work wakes interruptible waits without fabricating a signal (`TWA_SIGNAL`);
  the woken syscall then follows its normal restart policy.
- io_uring covers fixed files and buffers with sparse tables and tags, provided
  buffer rings, registered ring descriptors, personalities, `SINGLE_ISSUER`,
  `DEFER_TASKRUN`, mixed-size SQEs and CQEs, user-memory rings (`NO_MMAP`, which
  need shared linear memory), and
  operations built on the kernel's existing file, socket, futex, epoll and wait
  machinery. The probe reports what is implemented. Pages that registrations
  retain survive `munmap` and replacement (`mm/retained.rs`).
- AIO rings are `VM_DONTCOPY`: a fork child has neither the mappings nor the
  contexts.

## Signal-driven I/O

`O_ASYNC` follows `fs/fcntl.c` (`fasync.rs`). An open file's owner
(`F_SETOWN`, `F_SETOWN_EX`, `FIOSETOWN`, `SIOCSPGRP`) is stored as a kernel pid,
translated into the asker's pid namespace each time it is read. Objects that
signal keep lists of the files that asked (`FileObject::fasync`), and
`kill_fasync` fires where Linux's does: pipes and FIFOs, terminals and ptys,
Unix and netlink sockets, inotify. `F_SETSIG` picks the signal and fills
`si_code`, `si_band` and `si_fd`. IP sockets learn readiness from network
wakeups, where nothing may be sent, so their signals are queued and sent from
the timer driver. TCP urgent data sends `SIGURG`. Leases and dnotify signal
through the file's owner too.

## Terminals

`tty/` follows `drivers/tty`. The line discipline, pseudo-terminals and job
control live in the kernel; the host provides only raw byte streams. One line
discipline, the kernel's, is needed because echo, editing, `^C` and `^Z` must
follow the guest's termios and foreground group, which the host's discipline
cannot know.

- A terminal is its termios and `n_tty` state, window size, the session it
  controls with its foreground group, and its device. A session leader acquires
  a terminal it opens that no session has, or takes one with `TIOCSCTTY`;
  children inherit it and `setsid` drops it. Background reads stop with
  `SIGTTIN`, background writes under `TOSTOP` with `SIGTTOU`; an orphaned group
  gets `EIO`. A hangup ends the files open on the terminal.
- **The console.** The host's terminal is `/dev/hvc0` (229:0), as a
  hypervisor's console is a virtual machine's. The embedder hands the kernel the
  host side of a terminal in raw mode (`Console`), and the kernel opens it for a
  new process as getty does for a login: that process leads its session and
  gets the console as its controlling terminal. It is not `/dev/console`, whose
  files have no job control.
- **Pseudo-terminals** are Unix98 ptys (`tty/pty.rs`, `tty/devpts.rs`):
  `/dev/ptmx` creates a pair with a discipline each, joined by an 8 KiB buffer
  per direction. Slaves appear in the devpts instance mounted at `/dev/pts`.
  Packet mode, `TIOCSIG` and `TIOCGPTPEER` work as on Linux.

## Pseudo filesystems

`/proc`, `/sys` and `/dev` expose kernel state, so they are in the kernel.
`procfs/` follows `fs/proc`. `/sys` (`sysfs.rs`) has the network interfaces of
the mounter's network namespace, the cgroup mount point `fs/cgroup` and a few
kernel entries. `/dev` is an ordinary memory filesystem with device nodes; the
kernel finds drivers by device number at open (`chrdev.rs`), as Linux's
devtmpfs and `chrdev_open` do, so an embedder's own root or a guest's `mknod`
gets the same devices. Sysctls (`sysctl.rs`) are one table of tunables exposed
under `/proc/sys`.

## Control groups

One cgroup v2 hierarchy (`cgroup/`, after `kernel/cgroup/cgroup.c`), mounted as
`cgroup2` (`/sys/fs/cgroup` in the default root), with the `cpu`, `io`, `memory`
and `pids` controllers. All cgroup state is one tree behind one lock (Linux's
`cgroup_mutex` and `css_set_lock` together); the task table is locked before the
tree, never after. Linux's rules hold: the no-internal-process rule, threaded
subtrees, delegation, `nsdelegate`, depth and descendant limits, `cgroup.kill`,
`cgroup.freeze`, `CLONE_INTO_CGROUP`, and cgroup namespaces. A control file acts
with its opener's credentials, cgroup and pid namespace.

- `pids.max` refuses forks past it (`EAGAIN`) and counts them in `pids.events`.
- `cpu.stat` adds up the CPU time the execution layer charged tasks with.
  `cpu.max` is enforced: a task that finds its cgroup's quota spent is throttled
  until the next period. `cpu.weight` is kept and shown only, since the host
  schedules threads.
- `io.stat` counts reads and writes through the VFS by filesystem device;
  `io.max` is kept, not enforced.
- The `memory` controller shows the subtree's address spaces in
  `memory.current`, `memory.peak` and `memory.stat`. Nothing is charged as pages
  are touched, so `memory.max`, `memory.high`, `memory.low` and `memory.min` are
  kept and shown but bound nothing.

## Kernel log

`printk.rs` follows `kernel/printk/printk.c`: a ring of records (128 KiB, newest
kept) with sequence numbers, facility, level and time since boot. The kernel
logs its banner and messages where Linux would; the embedder adds machine
warnings through `Kernel::printk`. `syslog(2)`, `/proc/kmsg` and `/dev/kmsg`
behave as on Linux, and `kernel.dmesg_restrict`, `kernel.printk` and
`kernel.printk_devkmsg` are sysctls. There is no console output.

## Process accounting

`acct(2)` (`acct.rs`, `CONFIG_BSD_PROCESS_ACCT_V3`) writes a 64-byte `acct_v3`
record per pid namespace that accounts, when a process's last task is done and
before it is a zombie. Free-space checks suspend and resume accounting with
Linux's default thresholds.

## Core dumps

`coredump.rs` follows `fs/coredump.c`. A signal whose default action dumps core
(`SIGQUIT`, `SIGILL`, `SIGTRAP`, `SIGABRT`, `SIGBUS`, `SIGFPE`, `SIGSEGV`,
`SIGXCPU`, `SIGXFSZ`, `SIGSYS`) makes the task that took it dump in its
`exit_mm`, while its memory still exists. A wasm trap counts: the execution
layer hands the kernel the trap's signal (`Control::fault`) before the task's
`exit_mm`, so a trap dumps core like any other fatal signal.

- `kernel.core_pattern` (default `core`) names the file relative to the dumping
  task's working directory, with Linux's `%` specifiers and
  `kernel.core_uses_pid`. The file is created `0600`, owned by the dumper, and
  stops at `RLIMIT_CORE`.
- `|helper args` starts the helper as root in the initial namespaces with the
  core on its standard input, through the embedder's `UsermodeHelper`; without
  one, nothing is dumped.
- A dump sets `WCOREDUMP` in the wait status, `ACORE` in the accounting record,
  and `PIDFD_INFO_COREDUMP`.

The core is an ELF32 little-endian `ET_CORE` file with machine `EM_NONE` (wasm
has none):

1. The ELF header, a `PT_NOTE` header, and `PT_LOAD` headers for the mapped
   ranges, as `elf_core_dump` iterates them. Unmapped holes get neither headers
   nor bytes. `p_filesz` is 0 for `MADV_DONTDUMP` ranges or when
   `/proc/<pid>/coredump_filter` leaves out private anonymous memory.
2. Notes named `CORE`: `NT_PRSTATUS` (signal, pids, times; no registers, since
   wasm has none), `NT_PRPSINFO`, `NT_SIGINFO`, `NT_AUXV` and `NT_FILE`.
3. Zero padding to a 4096-byte boundary, then the included ranges byte for
   byte.

## Current limitations

- Guest loads and stores are not checked against page protections or the page
  map; only kernel copies are. The exceptions are host-protected ranges: the
  [low guard](#guard-page-at-address-0) and read-only shared views. Null loads
  read zeroes instead of faulting.
- Shared mappings kept as copies are coherent only at synchronisation points,
  and futexes in them work only within one process. Pages past the end of a
  mapped file read zeroes instead of raising `SIGBUS`.
- Mapped-file timestamps are marked conservatively; the kernel cannot detect
  individual guest writes.
- `memory.*` cgroup limits and `io.max` are not enforced; scheduling policies,
  priorities and affinity are advisory.
- io_uring has no `SQPOLL`, `IOPOLL` or `HYBRID_IOPOLL` (`EINVAL`) and no
  `RECV_ZC`.
- AIO and io_uring need host shared pages; without them setup fails with
  `ENOMEM`.
- Wasm's atomic wait and notify instructions bypass the kernel's futexes
  ([Execution](execution.md#atomic-waits)).
- epoll enforces neither `reverse_path_check`'s wakeup-path limits nor
  `fs.epoll.max_user_watches`. Signal-driven I/O does not implement
  `SOCKWQ_ASYNC_WAITDATA`.
- The guard page is not applied on hosts without `mprotect` (Windows).

For limits that come from wasm itself (no native code, no MMU, stack switching)
see [Compatibility](compatibility.md).
