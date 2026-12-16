# Native runner (`wlk-native`)

`wlk-native` (`wlk/crates/native`) is an experimental Linux x86_64 runner that
executes native ELF programs on the host CPU while routing a selected set of
their Linux syscalls through the WLK kernel, VFS and network stack. It exists to
exercise the kernel's syscall implementations with real native programs (static
and dynamic musl and glibc binaries, BusyBox, Bash) independently of the wasm
engine. It is not a general Linux environment and not a security boundary.

The crate's [README](../../wlk/crates/native/README.md) is the detailed
reference: options, launch paths, the syscall boundary table, testing tiers and
troubleshooting. This page summarizes the architecture and the current
limitations.

## How it works

```text
native ELF on host CPU
  |  syscall
  v
seccomp filter  -- wrong arch: kill; x32: ENOSYS
  |-- narrow native allowlist --> SECCOMP_RET_ALLOW, runs in Linux
  v
ptrace stop on the supervisor thread
  |-- translated call ---------> bridge args and pointers
  |                               -> Caller + SyscallEntry(Dispatch) -> WLK Kernel
  |                               -> drain task work and GuestActions
  |                               -> write result registers, skip host syscall
  `-- anything else -----------> -ENOSYS
```

- **Interception.** The child sets `PTRACE_TRACEME` and `no_new_privs`, installs
  a seccomp filter that traces every x86_64 syscall, then `execve`s. Ptrace uses
  `PTRACE_O_EXITKILL`, so tracees die with the supervisor. No root, namespaces
  or cgroups are needed (`src/platform.rs`).
- **Dispatch.** A translated call becomes a typed `wlk_syscalls::Syscall`
  and goes through the same `SyscallEntry(Dispatch)` entry the wasm path uses, so
  the kernel's checks are unchanged. The runner is an ABI translator and process
  supervisor, not a second syscall implementation (`src/main.rs`, `src/fs.rs`,
  `src/net.rs`, `src/newfd.rs`, `src/ioctl.rs`, `src/sync.rs`, `src/wait.rs`).
- **Passthrough allowlist.** Calls libc startup needs (anonymous `mmap`,
  `mprotect`, `munmap`, `brk`, `madvise`, `msync`, `mincore`, `membarrier`,
  `set_robust_list`, restricted `mremap`, `sigaltstack`, `rseq`, selected
  `arch_prctl`, `PR_SET_VMA`, `prlimit64` of the caller's own memory limits)
  run in Linux when their arguments pass the predicates in `src/main.rs`. The
  seccomp filter applies the same predicates and returns `SECCOMP_RET_ALLOW`
  for them, so they cost no ptrace stop. vDSO calls run without a stop.
- **Pointer bridge.** WLK's ABI and `UserMemory` use 32-bit guest addresses; the
  tracee uses 64-bit ones. Each call gets a bounded `BridgeMemory` of the
  buffers it may touch, read and written with `process_vm_readv`/`writev`.
  Addresses WLK retains across calls (TID and futex words) get stable 32-bit
  aliases per address space (`AliasRegistry`, `src/memory.rs`). Native structs
  that differ from WLK's are converted explicitly (iovecs, `statx` to
  `struct stat`, wait status, selected socket addresses and ioctls).
- **Event loop.** Ptrace belongs to one OS thread, so the supervisor runs a
  Tokio `LocalSet` on the thread that created the tracee. Pending WLK calls are
  local futures; the loop polls `waitpid(__WALL | WNOHANG)` and, when idle,
  waits on a `SIGCHLD` signalfd, a completed WLK call, a forwarded signal, or a
  5 ms tick for WLK work aimed at tasks running native code
  (`src/runtime.rs`, `src/scheduler.rs`).
- **Clocks.** vDSO clock reads never stop in the supervisor, so the WLK host
  (`src/clock.rs`) uses the host `CLOCK_MONOTONIC` as WLK's monotonic clock and
  absolute deadlines a guest computes from the vDSO mean the same instant in
  WLK. The caller's CPU-time clocks and `getrusage` read the tracee's `/proc`
  accounting (`src/cputime.rs`), since WLK would charge the supervisor.
- **Identities.** The scheduler keeps native TIDs (for ptrace), WLK `TaskId`s,
  the virtual PIDs/TIDs the guest sees, and an address-space id that scopes
  pointer aliases.
- **Processes and threads.** For `clone`, the runner asks WLK first
  (`ThreadSpawn` or `Clone`), records the approval, lets the native clone
  happen, and rewrites the result to the virtual id. Native `fork` runs as
  `clone(CLONE_PARENT | SIGCHLD)` so the supervisor is the real host parent and
  can reap tracees; WLK keeps the guest-visible tree. `vfork` and
  `clone(CLONE_VM | CLONE_VFORK)` (`posix_spawn`) run as native vforks that
  WLK models as a fork whose parent waits for vfork-done. On exit, WLK
  `exit_mm` (clear-TID) runs while the native address space is still readable,
  and a thread group's WLK exits are held until all its native threads are gone.
- **Signals.** WLK decides, Linux delivers (`src/signal.rs`). `rt_sigaction`,
  `rt_sigprocmask` and `rt_sigreturn` run through WLK and then natively, so
  dispositions and masks are mirrored. `kill`/`tgkill`/`tkill` and WLK's own
  signals (`SIGPIPE`, `SIGCHLD`, timers) are generated in WLK, which interrupts a
  WLK call the target is parked in; each handler frame becomes a host signal to
  the native thread. Restart semantics (`EINTR`, `SA_RESTART`, temporary masks
  of `ppoll`/`pselect6`/`epoll_pwait`/`rt_sigsuspend`) follow Linux. Tracees run
  in their own process group; the supervisor reads terminal and termination
  signals from a signalfd and raises them in WLK.
- **Exec and dynamic ELF.** `src/elf.rs` validates bounded ELF64 x86_64
  `ET_EXEC`/`ET_DYN` images, and `NativeBinfmt` (`src/exec.rs`) applies the same
  checks when WLK loads an image. A dynamic program's interpreter is read
  through WLK, staged in an executable memfd, and started with the guest program
  path as operand, so `DT_NEEDED` and `$ORIGIN` lookups go through WLK's
  filesystem.
- **File mappings.** A private file mapping, and a read-only shared mapping of
  a file WLK serves itself, is snapshotted through WLK (`Statx`, `Pread64`) and
  copied into a native anonymous mapping created by injecting `mmap`/`mprotect`
  into the stopped tracee (`src/mapping.rs`, `src/injection.rs`). A shared
  mapping of a root or volume file maps that file's *host twin*: the supervisor
  reopens the host file beneath the root or volume directory, checks it is the
  inode WLK reports, and the tracee maps it natively (`src/twin.rs`).
- **Host objects.** Some guest descriptors must be real host objects: memfds,
  pipes, `/dev/shm` files, `/proc/self/mem`, sockets to host services and host
  devices. The supervisor holds the host descriptor and installs a WLK file for
  it through a hidden `hostfs` mount and `Kernel::install_file`
  (`src/hostfd.rs`, `src/hostfs.rs`). WLK owns the descriptor number, `dup`,
  fork inheritance, `CLOEXEC` and readiness (an epoll thread wakes WLK pollers);
  the runner serves the calls WLK cannot (`src/hostops.rs`). Mapping one is a
  native mapping of the host file.
- **Host sockets.** When WLK finds no listener for an AF_UNIX `connect`, the
  address is checked against an allowlist (Wayland, D-Bus, PipeWire, X11 and
  each `--host-socket`), resolved through the root and volumes and
  canonicalised, and the supervisor connects a host socket and installs it as a
  host object (`src/hostsock.rs`). `SCM_RIGHTS` carries host objects across in
  both directions (`src/msg.rs`), which is what Wayland's `wl_shm` needs.
- **Host devices.** DRM render nodes, and devices named with `--host-device`,
  open as host objects. Before the first `ioctl` or `mmap` in a process, the
  supervisor installs a *twin* of the open file in the tracee's native
  descriptor table at the WLK number, through the seccomp user-notification
  listener's `SECCOMP_IOCTL_NOTIF_ADDFD` (`src/notify.rs`), and the call then
  runs natively, since driver `ioctl` structures hold nested user pointers.
  Calls that carry descriptors (PRIME, syncobj, sync_file, dma-buf sync files,
  leases, i915 and amdgpu fences) are converted (`src/device.rs`).
- **Filesystem and network.** `--root DIR` (default `/`) selects a host-backed
  WLK root; `--volume HOST:GUEST[:ro]` mounts more host directories
  (`src/volumes.rs`). These are VFS views, not `chroot` or mount namespaces.
  The network is WLK's socket layer over the host socket backend: the host's
  loopback is reachable at `10.0.2.2`, and a guest listener on a wildcard or
  non-loopback address is published on host `127.0.0.1` at the same port.

## Current limitations

These hold for the runner today. Each workaround in the source carries a
`TODO` comment; `rg -n 'TODO|FIXME|ENOSYS|unsupported' wlk/crates/native/src`
lists them.

**Isolation**

- Not a sandbox: the process runs with the caller's uid, native memory, TLS and
  signal setup are done by Linux, and the filesystem and network are
  host-backed. Host sockets, devices and twins deliberately widen host access,
  gated by the allowlists and confined to the guest root.

**Memory and addresses**

- WLK sees 32-bit aliases of native 64-bit pointers. Native `brk`, anonymous
  mappings, protection changes and TLS run in Linux and are not represented in
  WLK's memory accounting or page map.
- Private file mappings, and read-only shared ones of files with no host file,
  are snapshots: later writes to the file are not visible, and access past EOF
  reads zeroes instead of raising `SIGBUS`. Writable `MAP_SHARED` of WLK's own
  files (its tmpfs) returns `ENOSYS`. Some mmap flags, and fixed mappings that
  would cover the injected syscall instruction, are rejected.
- `mmap` with `PROT_EXEC` of a file on a `noexec` WLK mount fails with `EPERM`,
  but `mprotect(PROT_EXEC)` runs natively, so a mapping made without
  `PROT_EXEC` can still become executable.
- An unexpected signal stop during mapping injection fails the run. Cleanup
  failures during injection leave pages mapped until process teardown.
- The default `UserMemory` compare-exchange is a read followed by a write, so
  PI futexes and `FUTEX_WAKE_OP` are unsupported. `set_robust_list` runs
  natively, so Linux walks the list at thread exit and its futex wakes do not
  reach WLK waiters.

**Clocks and CPU time**

- WLK derives `CLOCK_BOOTTIME` and the coarse clocks itself, so they can differ
  from the vDSO values across host suspend.
- CPU clocks naming another task return `EINVAL`; `RUSAGE_CHILDREN` and `wait4`
  rusage come from WLK, which charges the supervisor's thread time; `rusage`
  counters beyond times, faults and `ru_maxrss` are zero. `ITIMER_VIRTUAL`,
  `ITIMER_PROF` and POSIX timers on CPU-time clocks return `EINVAL`.

**Processes, exec and signals**

- `clone3`, process clones sharing `CLONE_VM` other than vfork, custom child
  stacks for fork, and other unusual clone flag combinations are unsupported;
  thread creation covers the pthread-style subset.
- `wait4` with a non-null `rusage` returns `ENOSYS`.
- Because native processes are created with `CLONE_PARENT`, host `/proc`
  parentage differs from the guest's view.
- `execve` from a multithreaded process returns `ENOSYS` (no `de_thread`). A
  host exec failure after WLK committed the new image kills the task. With
  explicit loader invocation, `AT_EXECFN` and `/proc/self/exe` name the loader
  memfd, and the loader reopens the main program by path, which can race a host
  write. Empty-path `execveat` and dynamic targets relative to a custom dirfd
  are rejected. Canonicalizing CLI paths loses symlink spelling, which can change
  `$ORIGIN`.
- The dynamic launch forks after the Tokio runtime started; the child path is
  kept allocation-free. Hosts without `MFD_EXEC` use a fallback.
- A host signal sent straight to a tracee parked in a WLK call is noticed by a
  20 ms poll of `/proc`. Handlers see `SI_TKILL` from the supervisor rather
  than WLK's `siginfo`. Group stops and `SIGCONT` are not routed to native job
  control. Real-time signals queued twice in WLK coalesce natively unless
  blocked. Timer `sigval`s are 32-bit in WLK, so glibc `SIGEV_THREAD` timers do
  not work.
- There is no controlling terminal or job control: an interactive Bash shows a
  prompt but `fg`, `bg`, Ctrl-C and Ctrl-Z do not work. Only a small set of
  terminal ioctls is translated.

**Host objects and devices**

- memfds' `fstat` and `/proc/self/fd` links show the hostfs file, not
  `memfd:`. `/dev/shm` descriptors report the host's status (host owner) while a
  path `stat` shows WLK's view, and `O_APPEND` on them is not kept. Host pipes
  have no `splice`/`tee`.
- `bind`/`listen` on host socket paths stay in WLK. `SCM_RIGHTS` to a host
  socket takes only host objects; WLK sockets and eventfds fail with
  `EOPNOTSUPP` until they get host twins.
- Device descriptor conversion covers the calls listed above; atomic commits'
  `IN_FENCE_FD`/`OUT_FENCE_PTR` properties, other drivers' fence `ioctl`s,
  `ioctl`s returning a descriptor (`UDMABUF_CREATE`), and WLK eventfds for
  `DRM_IOCTL_SYNCOBJ_EVENTFD` (`EBADF`) are not handled. Host devices need
  `SECCOMP_ADDFD_FLAG_SEND` (Linux 5.14). GPU passthrough has only been checked
  by layout and with `/dev/zero`; the README lists the manual checks for a GPU
  host.
- Native `/proc` views (`maps`, `smaps`, `smaps_rollup`, `auxv`) cover the
  caller's own process only and are snapshots taken at open; writes fail with
  `EPERM` rather than `EBADF`.

**Syscall coverage**

- Only the scalar `fcntl` commands, record locks and the seal commands are
  translated; other pointerful ioctls need explicit layouts.
- `dup2` is mapped onto `Dup3` with the same-descriptor case handled in the
  runner, since WLK has no `Dup2` operation.
- Cross-process copies are bounded: Linux's partial-copy results are not
  reproduced for every invalid or cross-page buffer, and some translators
  manufacture faults instead of returning the exact errno (`EFAULT`, `E2BIG`,
  `ENAMETOOLONG`).
- The network backend owns its own reactor and resolver rather than using the
  WLK `Host`.

**Browsers**

- Headless Chromium (`--dump-dom`) and headed Chromium on headless weston
  (software rendering over `wl_shm`) work. crashpad cannot `ptrace`
  (`ENOSYS`), the GPU process exits without a Vulkan device, and
  `rt_tgsigqueueinfo`, `rt_sigtimedwait` and `clone3` return `ENOSYS`.
- WLK does not collect `SCM_RIGHTS` reference cycles (a socket queued on
  itself) as Linux's unix garbage collector does. About one headless run in 10
  to 15 ends with only Chromium's two crashpad handlers left, waiting in WLK on
  their client sockets; what holds their peers open is not yet known.
- WLK's procfs reports `st_nlink` 2 for `/proc/<pid>/task`; the runner's
  `stat` conversion counts the directory's entries instead, which Chromium's
  sandbox thread check needs. Remove that workaround (`task_links` in `fs.rs`)
  once WLK's procfs reports the count itself (wasmerio/wasmer-next#93).

**Missed wait events**

- Under headless Chromium, `waitpid(-1, __WALL | WNOHANG)` sometimes returns 0
  while `waitpid(tid, __WALL | WNOHANG)` of a stopped tracee returns its
  pending seccomp stop. The supervisor therefore waits for each tracee in turn
  when the wildcard wait reports nothing (every 20 ms at most) and counts the
  stops it catches (`--trace` logs each and the total at exit). The missed
  tracees are ordinary threads and leaders whose tracer and parent are the
  supervisor's waiting thread, every missed stop is a seccomp stop, and a
  wildcard wait issued microseconds later reports the same stop: the wildcard
  wait is blind for a moment, not for good. `waitid` cannot replace `waitpid`,
  as its `siginfo` drops the ptrace event bits. The cause is still open.

**Tests**

- Test tiers that need a musl compiler (`MUSL_CC`), the optional Bash and
  BusyBox fixtures, host programs (dash, python, curl, node, tar), Wayland
  development files, weston or Chromium are skipped when those are missing, so
  a passing run does not prove those tiers ran. See the README's
  [Testing](../../wlk/crates/native/README.md#testing) section.
