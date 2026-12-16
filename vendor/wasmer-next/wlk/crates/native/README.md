# WLK Native Runner

`wlk-native` is an experimental Linux x86_64 runner. It executes Linux ELF instructions on the host CPU while routing a selected set of Linux syscalls through WLK's kernel, VFS, and network stack. It is an MVP compatibility layer, not a general Linux environment or a hardened sandbox.

See [the native runner architecture page](../../../docs/architecture/native-runner.md#current-limitations) for its current limitations.

## Contents

- [Compatibility and security boundary](#compatibility-and-security-boundary)
- [Quick start](#quick-start)
- [How a process starts](#how-a-process-starts)
- [How a syscall is handled](#how-a-syscall-is-handled)
- [Address-space and pointer bridge](#address-space-and-pointer-bridge)
- [Threads, processes, and task cleanup](#threads-processes-and-task-cleanup)
- [Dynamic ELF loading and exec](#dynamic-elf-loading-and-exec)
- [Memory mappings](#memory-mappings)
- [Which side handles a syscall](#which-side-handles-a-syscall)
- [Filesystem, descriptors, and volumes](#filesystem-descriptors-and-volumes)
- [Networking](#networking)
- [Terminal and signals](#terminal-and-signals)
- [Testing](#testing)
- [Troubleshooting](#troubleshooting)
- [Source map](#source-map)

## Compatibility and security boundary

### Host requirements

- Linux x86_64 host and 64-bit little-endian x86_64 ELF programs.
- ELF `ET_EXEC` and `ET_DYN` images are accepted when their headers and segments pass bounded validation.
- Linux seccomp, ptrace, `process_vm_readv`/`process_vm_writev`, and a usable `/proc/<supervisor-pid>/fd` path are required.
- The runner is designed to run as an ordinary user. It does not require root, cgroups, or namespaces. The child uses `PTRACE_TRACEME`, sets `no_new_privs`, then installs its seccomp filter before `execve`.
- Ptrace uses `PTRACE_O_EXITKILL`; if the supervisor exits unexpectedly, Linux kills the tracees rather than leaving them running without mediation.
- A C compiler is needed for the raw integration fixtures. Static musl and optional shell/dynamic fixture tiers need the toolchains described in [Testing](#testing).

The seccomp filter checks `seccomp_data.arch` first. A syscall from a non-x86_64 ABI kills the tracee; an x32 syscall number returns `ENOSYS`. The native allowlist returns `SECCOMP_RET_ALLOW`. Other syscall entries return `SECCOMP_RET_TRACE`, causing the ptrace supervisor to translate the call into WLK or return `ENOSYS`.

### What is and is not isolated

This runner does not create a separate host namespace or change the calling user's host identity. With the default `--root /`, WLK's host-backed VFS exposes the host filesystem subject to the permissions of the user running `wlk-native`. `--root DIR` selects the host directory used as the WLK filesystem root; it is a VFS view, not `chroot(2)` or a mount namespace. Volumes expose additional host directories. The network backend uses host sockets.

Guest AF_UNIX sockets can reach host services whose sockets the allowlist names (see [Host sockets](#host-sockets)): by default the Wayland compositor, the session and system D-Bus, X11, and PipeWire. That deliberately widens what the guest can talk to on the host.

The syscall filter and WLK routing are useful for exercising WLK's syscall implementations. They do not make this an appropriate security boundary for untrusted programs. In particular, native memory, TLS, and signal setup are still performed by Linux, the process runs with the caller's UID, and the configured filesystem and network are intentionally host-backed. Use only with programs you trust and with host paths you intend to expose.

The implementation supports the tested subset described below. An unrecognized or unsupported syscall normally returns `ENOSYS`; this is not a complete Linux syscall implementation. Some libc runtime calls bypass WLK through the explicit native allowlist, and vDSO calls such as clock reads can run without a syscall stop.

## Quick start

```sh
cargo run -p wlk-native -- [--trace] [--root DIR] [--volume HOST:GUEST[:ro]]... [--host-socket PATH]... [--host-device PATH]... PROGRAM [ARGS...]
```

Runner options must precede `PROGRAM`; everything after it is passed to the guest. `PROGRAM` names a host ELF file, including when a dynamic program must also be reachable through the guest filesystem.

| Option | Meaning |
| --- | --- |
| `--trace` | Print adapter syscall diagnostics to stderr. |
| `--root DIR` | Use the host directory as the WLK filesystem root; defaults to `/`. |
| `--volume HOST:GUEST[:ro]` | Mount a host directory at an absolute guest path; repeat for multiple volumes. |
| `--host-socket PATH` | Let guest AF_UNIX sockets connect to this host socket path (or `@name` abstract name; a trailing `*` matches the rest of one path component) in addition to the defaults; repeatable. See [Host sockets](#host-sockets). |
| `--host-device PATH` | Let the guest open this host character device (by its device number) besides the DRM render nodes, which are always allowed; repeatable. See [Host devices](#host-devices). |
| `--help` | Print the CLI usage. |

The runner returns the root guest process's exit code, or `128 + signal` for a native signal termination.

For example, an initial static binary may be launched directly from an absolute host path:

```sh
cargo run -p wlk-native -- --trace /path/to/busybox echo hello
```

The initial static image is executed by the host before its later syscalls are mediated. It does not need to be located under the guest `--root` or a volume. Dynamic initial images follow a different path and must be visible through WLK; see [Dynamic ELF loading and exec](#dynamic-elf-loading-and-exec).

### Root and volume example

`--volume HOST:GUEST` adds a writable host directory at an absolute guest path. Append `:ro` to mount it read-only. Missing guest mountpoint directories are created in the selected WLK root, so the host user must have permission to create them.

```sh
mkdir -p /tmp/wlk-native-root /tmp/wlk-native-data
printf 'hello from the host volume\n' > /tmp/wlk-native-data/example.txt

cargo run -p wlk-native -- \
  --root /tmp/wlk-native-root \
  --volume /tmp/wlk-native-data:/data:ro \
  "$PWD/crates/native/tests/fixtures/busybox" ls -l /data

cargo run -p wlk-native -- \
  --root /tmp/wlk-native-root \
  --volume /tmp/wlk-native-data:/data:ro \
  "$PWD/crates/native/tests/fixtures/busybox" cat /data/example.txt
```

The shell commands above assume the optional BusyBox fixture has been downloaded. The runner inherits the host environment and standard input/output/error. It starts the guest working directory at the host current directory when that directory is inside the selected root; otherwise it starts at guest `/`.

### Download optional static Bash and BusyBox

```sh
crates/native/tests/fixtures/download-fixtures.sh
```

The script requires Nix and `sha256sum`. It uses `nix copy` to fetch pinned static x86_64 musl binaries from the signed `cache.nixos.org` binary cache; it does not evaluate a package set or build packages locally. It checks the pinned NAR and executable SHA256 values before atomically installing the ignored `bash` and `busybox` files. Pass an output directory as the first argument to install them elsewhere. The existing [`build-bash.sh`](tests/fixtures/build-bash.sh) and [`build-busybox.sh`](tests/fixtures/build-busybox.sh) scripts remain available for local Nix builds. See the [fixture README](tests/fixtures/README.md) for the pins and fixture details.

## How a process starts

WLK creates the process model before the guest ELF begins execution. The CLI arguments and inherited environment are copied into `ProcessConfig`, a WLK root task is created, and its standard streams are attached to the host process's stdin, stdout, and stderr.

For an initial static program, the native child is forked and stopped before the Tokio runtime is created. Dynamic preparation needs the WLK filesystem first, so its child is forked after runtime startup. The latter child path uses prebuilt buffers and syscall-level setup before `execve`, without Rust allocation or locks after fork.

Static and dynamic initial programs then use different launch paths:

| Image | Initial launch path | Filesystem identity |
| --- | --- | --- |
| Static | The host child calls `execve` on the supplied program path. The child is already traced and filtered. | The executable itself may be anywhere on the host. Its later file syscalls use the WLK root and volumes. |
| Dynamic | The runner maps the host program path to a guest path, asks WLK to load that path, reads the program's `PT_INTERP` through WLK, stages the loader, then starts the loader with the guest program path as its operand. | Program, interpreter, and shared libraries must be visible in the selected WLK root or a mounted volume. |

For a dynamic initial program, the host path must lie under the canonicalized `--root` or one of the `--volume` host directories. The runner preserves the guest-visible main-program path as the loader operand so `$ORIGIN` runpaths are evaluated relative to the program. For recognized glibc and musl loader names it also uses `--argv0` to preserve the guest's original `argv[0]`. Canonicalizing the host path means symlink spelling is not preserved.

## How a syscall is handled

The runner combines two execution models:

```mermaid
flowchart LR
    Guest[Guest instructions on host CPU] -->|syscall| Filter[seccomp filter]
    Filter -->|SECCOMP_RET_TRACE| Ptrace[ptrace stop on supervisor thread]
    Ptrace --> Classify{Classify syscall}
    Classify -->|small startup allowlist| Linux[Continue in Linux]
    Linux --> Guest
    Classify -->|translated call| Bridge[Bridge native args and pointers]
    Bridge --> Entry[Caller + typed SyscallEntry Dispatch]
    Entry --> WLK[WLK Kernel, VFS, or network]
    WLK --> Actions[Drain task work and guest actions]
    Actions --> Result[Set native result registers]
    Result --> Guest
    Classify -->|unsupported| Result
```

At a traced syscall entry the supervisor reads the x86_64 register state: syscall number from `orig_rax` and the six Linux syscall arguments from the x86_64 argument registers. The syscall number and arguments are not dispatched to the host kernel by default.

For a WLK-routed call, the adapter:

1. Finds the WLK task associated with the stopped native TID.
2. Translates the Linux number, scalar values, and pointed-to data into a typed `wlk_syscalls::Syscall` and WLK-compatible pointers.
3. Constructs a `Caller` and invokes `SyscallEntry(Dispatch).call(...)` against the WLK `Kernel`.
4. Runs WLK task work and collects pending `GuestAction`s such as child creation, exec handoff, or exit cleanup.
5. Writes the result into the tracee's registers and resumes it.

Successful WLK results use the Linux raw syscall ABI. Errors become negative errno values. To skip the original host syscall, the ptrace adapter sets `orig_rax` to `-1` and places the result in `rax` before continuing. If no translation exists, the runner returns `-ENOSYS` rather than invoking an unknown host syscall.

This goes through the existing typed WLK `Dispatch` entry, preserving the kernel syscall path and its checks. The native layer is an ABI translator and process supervisor; it is not a second filesystem or syscall implementation.

### Native passthrough allowlist

Some syscalls required by Linux process startup and libc continue natively. The current allowlist includes anonymous `mmap`, `mprotect`, `munmap`, `brk`, `madvise`, `msync`, `mincore`, `membarrier`, `set_robust_list`, restricted `mremap`, `sigaltstack`, `rseq`, selected `arch_prctl` FS/GS operations, `prctl(PR_SET_VMA, PR_SET_VMA_ANON_NAME)`, which names a native anonymous mapping, and `prlimit64` of the caller's own memory limits (`RLIMIT_DATA`, `RLIMIT_STACK`, `RLIMIT_RSS`, `RLIMIT_MEMLOCK`, `RLIMIT_AS`), queried or set, which Linux enforces on the native process. Other `prlimit64` calls, such as `RLIMIT_NOFILE`, go to WLK, which enforces those limits. The exact argument predicates live in [`main.rs`](src/main.rs).

The allowlist is intentionally narrow and is separate from the set translated to WLK. It does not mean all memory, signal, or process syscalls are passed through. Other unknown calls receive `ENOSYS`.

`--trace` prints adapter diagnostics for WLK typed calls and unsupported-syscall fallbacks. It is not a complete `strace`: native-allowlisted calls, vDSO operations, and some internal helper dispatches may not appear.

## Address-space and pointer bridge

The native process uses 64-bit pointers. WLK syscall ABI structures and `UserMemory` use 32-bit guest addresses. [`BridgeMemory`](src/main.rs) and [`AliasRegistry`](src/memory.rs) bridge the two without allocating a 4 GiB byte-for-byte copy of the native address space.

Each WLK call gets a bounded `BridgeMemory` view containing regions for the native buffers that call may read or write. For remote regions, `UserMemory::read` and `UserMemory::write` use `process_vm_readv` and `process_vm_writev` against the stopped tracee. Local argument or scratch data can be placed in a bounded local region. Direction flags enforce whether WLK may read or write each mapped region.

The adapter uses two kinds of address mapping:

- **Transient regions** map buffers for one syscall, including strings, I/O buffers, socket addresses, and ABI structs.
- **Stable aliases** map native addresses that WLK may retain across calls, such as thread TID and futex words. The registry keys aliases by native address-space ID. Forked processes inherit aliases for their copy-on-write address space; exec clears the old image's aliases.

Native structs that differ from WLK's ABI are converted explicitly where implemented. Examples include native x86_64 `iovec` to 32-bit WLK iovecs, WLK `statx` results to native `struct stat`, native wait status, selected socket address layouts, and selected ioctl payloads. Transfers and structures are bounded; Linux partial-copy behavior is not reproduced for every invalid or cross-page buffer.

## Threads, processes, and task cleanup

Linux ptrace relationships belong to an OS thread. The supervisor therefore runs on the same thread that created the tracee and established `PTRACE_TRACEME`. A Tokio `LocalSet` drives WLK syscall futures there; `JoinSet::spawn_local` keeps pending WLK calls associated with their native task without moving ptrace work to a worker thread.

The event loop polls `waitpid` with `__WALL | WNOHANG`, handles a ptrace event or completed WLK call, and yields to the WLK syscall futures after each step. When idle it waits for the next event instead of sleeping: a `SIGCHLD` signalfd (ptrace stops and tracee exits notify the tracer), a completed WLK call, a signal to forward, or a 5 ms tick for WLK work aimed at tasks running native code (a timer's signal). A blocked WLK operation can remain pending while the loop services other stopped native tasks.

### Performance

A WLK-routed syscall costs a ptrace stop and a WLK dispatch. With a release build on the reference host:

| Workload | Native | Before (1 ms idle sleep) | Event-driven loop | With the seccomp allowlist |
| --- | --- | --- | --- | --- |
| `dd if=/dev/zero of=/dev/null bs=1 count=20000` (40,000 syscalls) | 0.04 s | 172.5 s | 2.17 s | 2.1 s |
| `python3 -c pass` | | 2.31 s | 0.25 s | 0.22 s |
| `node -e 0` | | | | 0.52 s |

The native allowlist is part of the seccomp filter itself: the calls it accepts run with `SECCOMP_RET_ALLOW` and no ptrace stop at all, with the same argument checks the supervisor applies to calls the filter traces.

The scheduler keeps separate identities:

- **Native TID/PID:** Linux thread/process IDs used for ptrace, registers, and `process_vm_*`.
- **WLK `TaskId`:** internal task identity used by WLK calls and lifecycle actions.
- **Virtual Linux PID/TID:** the IDs returned to the guest by WLK process/thread operations.
- **Address-space ID:** shared by native threads in one process and used to scope stable pointer aliases.

For `clone` and thread creation, the adapter first asks WLK to create a thread or child process and records an approval. It then permits the matching native Linux clone event, associates the new native TID with the approved WLK task, and replaces the parent's native clone result with the virtual child ID. Where needed, the adapter writes virtual TIDs through the guest's requested TID pointers. Ordinary pthread create/join and fork/wait behavior have integration fixtures.

Native pthread-style `clone(CLONE_THREAD, ...)` translates to WLK `ThreadSpawn` and its `StartThread` action. Ordinary fork translates to WLK `Clone` and its `Fork` action. Linux supplies the actual child stack, native TLS, and address-space duplication; WLK approves the creation and supplies the virtual task identity. Failed native creation aborts the corresponding WLK child.

`set_tid_address` and the supported non-PI futex operations use WLK task and memory state. During task teardown, WLK `exit_mm` performs clear-TID cleanup while the native address space is still accessible. Futex PI operations and robust-list translation are outside the supported subset. An unaligned futex word returns `EINVAL`.

Native vDSO clock reads do not stop in the supervisor, so the WLK host ([`clock.rs`](src/clock.rs)) reports the host `CLOCK_MONOTONIC` as WLK's monotonic clock. Absolute deadlines a guest computes from the vDSO (timed `FUTEX_WAIT_BITSET`, `clock_nanosleep(TIMER_ABSTIME)`, `TFD_TIMER_ABSTIME`) therefore mean the same instant in WLK. `clock_gettime`, `clock_getres`, `clock_nanosleep`, `nanosleep`, `gettimeofday`, and `time` syscalls are translated to WLK clock calls. WLK charges CPU time through its host's thread clock, which is the supervisor's, so the CPU-time clocks of the caller (`CLOCK_PROCESS_CPUTIME_ID`, `CLOCK_THREAD_CPUTIME_ID`, and their pid-0 encodings) and `getrusage(RUSAGE_SELF | RUSAGE_THREAD)` are read from the tracee's `/proc` accounting instead ([`cputime.rs`](src/cputime.rs)). CPU clocks of other tasks return `EINVAL`, and `RUSAGE_CHILDREN` still comes from WLK.

There is a host-parent workaround for process creation: native `fork` is run as `clone(CLONE_PARENT | SIGCHLD)`, and process-style native clones gain `CLONE_PARENT`. This makes the supervisor the real host parent so it can reap tracees. WLK retains the guest-visible parent/child relationship and owns virtual `wait4` status. Host `/proc` parentage consequently differs from the guest's view.

`vfork` and `clone(CLONE_VM | CLONE_VFORK)` (glibc and musl `posix_spawn`, with its custom child stack) run as native vforks: the child shares the parent's memory and Linux keeps the parent stopped until the child execs or exits. WLK models them as a fork whose parent waits for vfork-done, as it only reaches memory through the bridge. The supervisor rewrites `fork`/`vfork` to `clone` and then restores the argument registers in both tasks, which Linux preserves across a syscall.

Other process creation is deliberately narrow. `clone3`, unusual clone flag combinations, other process clones sharing `CLONE_VM`, and process clones with custom child stacks are not supported. `execve`/`execveat` from a multithreaded address space returns `ENOSYS` before WLK commits the new image. Basic wait status is translated from WLK; non-null native `rusage` is unsupported.

On exit, the supervisor uses the native exit stop while the tracee address space is still accessible. It synthesizes a WLK exit when needed, drains exit actions, runs `exit_mm`, releases the WLK task once, and then continues native teardown. This keeps WLK task and memory lifetimes tied to native ptrace events.

## Dynamic ELF loading and exec

The ELF validator in [`elf.rs`](src/elf.rs) accepts bounded ELF64 little-endian x86_64 `ET_EXEC` and `ET_DYN` images with valid load segments and at most one well-formed `PT_INTERP`. WLK's [`NativeBinfmt`](src/exec.rs) uses the same checks when WLK loads a guest image.

For an initial dynamic launch, the runner:

1. Resolves the CLI host path to a guest path under `--root` or `--volume`.
2. Calls WLK `Kernel::exec` for the main program, so WLK resolves and validates the program image.
3. Reads the absolute interpreter path from the image's `PT_INTERP` segment, then opens and reads that path through WLK `Openat` and `Pread64` calls.
4. Stages the loader bytes in a supervisor-owned executable memfd and invokes that loader in the native tracee.
5. Passes the original guest program path to the loader. The loader performs relocations and opens dependencies such as `DT_NEEDED` libraries through intercepted WLK filesystem operations.

The guest root does not need to contain `/proc`; the memfd handoff uses the supervisor's `/proc/<pid>/fd` path. The host must expose procfs at that path. The main program, its `PT_INTERP`, shared libraries, and `$ORIGIN`-relative DSOs must be visible in the WLK filesystem view. A missing interpreter fails during WLK image preparation; missing dependencies produce loader errors. An interpreter that itself declares another `PT_INTERP` is rejected, preventing a second host-side interpreter lookup. A dynamic CLI program outside the selected root and volumes is rejected before launch.

Guest `execve` and supported `execveat` calls also go through WLK. After WLK commits the new image, the runner stages the validated bytes and hands them to Linux. Static exec uses the staged program; dynamic exec stages the guest-resolved loader and preserves the exec path and arguments for the loader. A host-side exec failure after WLK has committed terminates the native task so stale code is not resumed.

This is not byte-for-byte Linux exec identity. With explicit loader invocation, `AT_EXECFN` and `/proc/self/exe` identify the loader memfd rather than the main program, even though WLK retains the main guest image identity. The loader reopens the guest main pathname, so an external host write can race the WLK image snapshot. Empty-path `execveat` and dynamic executables named relative to a custom directory descriptor are rejected before commit. Full Linux multithreaded `de_thread` behavior is not implemented.

## Memory mappings

Anonymous mappings, heap setup, protection changes, and unmapping used by native startup run in Linux under the restricted native allowlist. The memory-management model and accounting are not fully represented in WLK.

For a regular-file `MAP_PRIVATE` mapping, or a read-only `MAP_SHARED` one of a file without a host file, [`mapping.rs`](src/mapping.rs) snapshots bytes through the WLK descriptor using typed `Statx`, `Fcntl64`, and `Pread64` calls. It then injects native anonymous `mmap`/`mprotect` operations into the stopped tracee and copies the bytes into its address space. The mapping is private after creation, and closing or reusing the WLK descriptor does not change its snapshot.

This has important differences from Linux file mappings:

- Later writes to the backing file are not visible in an existing mapping.
- Access beyond file EOF remains zero-filled rather than raising Linux `SIGBUS` after truncation.
- Host objects such as memfds (see [Host objects](#host-objects)) map natively, so shared mappings of them are shared.
- A `MAP_SHARED` mapping, read-only or writable, of a regular file of the root or a volume maps the host file itself (see [Host twins](#host-twins)), so stores through it and the descriptor's I/O see each other, from any process, as on Linux.
- A read-only `MAP_SHARED` mapping of a file with no host file (WLK's tmpfs) uses the same private snapshot: writes to the file stay invisible to it, and a later `mprotect(PROT_WRITE)` makes it private rather than shared. Writable `MAP_SHARED` returns `EACCES` when the descriptor is not open read-write, and `ENOSYS` for WLK's own files (its tmpfs), which have no host file.
- Some less common mmap flags and fixed mappings that would cover the injected syscall site are rejected.
- Native mappings and TLS are outside WLK's full memory accounting.

The synchronous per-TID injection helper in [`injection.rs`](src/injection.rs) uses ptrace syscall stops to run the native mapping operations and `process_vm_*` to copy page contents. This helper exists so file lookup and data reads still go through WLK while the process receives native pages the Linux loader can use.

It saves the registers, validates the syscall instruction at `RIP - 2`, suppresses the original syscall, and consumes the injected calls' ptrace stops with `waitpid` for that TID. No async yield occurs while an injected syscall is running, so the outer event loop cannot consume its stops. WLK file reads may yield between injections while that tracee remains stopped. The original register context is restored before the mmap result is returned. Unexpected signal stops during injection currently fail the run rather than executing a handler in the temporary context.

## Which side handles a syscall

The following table describes the current boundary. It is a guide to the tested adapter, not a complete Linux syscall list.

| Operation | Handling |
| --- | --- |
| Native ELF instructions | Executed by the host CPU in the tracee process. |
| Syscall interception | Linux seccomp `RET_TRACE` plus ptrace on every syscall entry, except rejected ABI cases. |
| Selected libc startup: anonymous memory, `brk`, protections, TLS, signal return/setup, `rseq`, selected FS/GS `arch_prctl` | Passed to Linux only when the native allowlist accepts the syscall and arguments. |
| File open/read/write/seek/stat/directory operations | Translated into WLK filesystem syscalls and WLK descriptors. |
| Process and thread identity, supported clone/fork/exec/wait, futex subset | WLK task/process calls plus native lifecycle events supervised by ptrace. |
| Socket operations in the adapter | Translated into WLK virtual network calls backed by host TCP/UDP sockets. |
| File-backed private `mmap` | File bytes read from WLK, then copied into a private native mapping. |
| Unsupported or unrecognized call | `-ENOSYS`; it is not sent through as an arbitrary host syscall. |
| vDSO entry points | May execute natively without a seccomp syscall stop. |

`poll`, `ppoll`, `select`, and `pselect6` are translated to WLK readiness calls on WLK descriptors; [`poll.rs`](src/poll.rs) converts native `timeval`, millisecond timeouts, and the `pselect6` sigmask pack. The epoll calls are translated the same way; the native packed 12-byte `epoll_event` is converted to and from WLK's 16-byte layout, and one wait returns at most 4096 events. `eventfd`/`eventfd2` and the timerfd calls are translated as well; native `struct itimerspec` matches WLK's layout. [`msg.rs`](src/msg.rs) translates `sendmsg`, `recvmsg`, `sendmmsg`, and `recvmmsg`, rebuilding the native 56-byte `msghdr`, 16-byte `iovec`, and 8-byte-aligned `cmsghdr` in WLK's layouts. `SCM_RIGHTS` passes WLK descriptors, honouring `MSG_CMSG_CLOEXEC` and `MSG_CTRUNC`; descriptors that do not fit the native control buffer are cut from the message and closed, as Linux never installs them. Basic TCP/UDP socket operations passing tests do not imply general readiness API or server compatibility. Signal dispositions are mirrored into WLK and delivery is native; see [Terminal and signals](#terminal-and-signals). The host's own `SIGCHLD` for a reaped tracee is suppressed because WLK owns wait status and sends its own.

## Filesystem, descriptors, and volumes

The WLK VFS owns guest descriptor semantics. The native adapter translates the common file operations used by the fixtures and shell utilities, including `openat`, `read`, `pread64`, `write`, `readv`, `writev`, `lseek`, `close`, stat-family calls, directory listing, `mkdir`, `rmdir`, `rename`, `unlink`, symlink/readlink, access checks, timestamps, and permissions.

Native x86_64 `struct stat` results are built by translating WLK `Statx` output (a `/proc/<pid>/task` directory reports Linux's two links plus one per thread, which WLK's procfs does not yet), and native `struct statfs` from WLK `Statfs64`. `creat`, `fadvise64`, `mount` and `umount2` (WLK's mount tree), `fsync`, `fdatasync`, `flock`, the inotify calls, `chroot`, `pivot_root`, `unshare`, and `setns` are translated too. The adapter also routes `dup`, `dup2`, `dup3`, the supported scalar `fcntl` commands, POSIX and open-file-description record locks (x86_64's `struct flock` has WLK's `flock64` layout, so it maps in place), and `pipe`/`pipe2` through WLK descriptors. Redirections, duplicated descriptor offsets, and basic pipelines have been exercised with the optional static Bash fixture.

### Host objects

Some guest descriptors must be real host objects: a memfd whose pages a host compositor maps, or a socket connected to a host service. [`hostfd.rs`](src/hostfd.rs) registers such a host descriptor and gives it a WLK descriptor by opening it through the hostfs driver ([`hostfs.rs`](src/hostfs.rs)). hostfs is mounted outside the guest's mount tree, and its root resolves no names: the supervisor opens each object's hostfs node directly with the host descriptor's access mode, and WLK installs the open file in the guest task (`Kernel::install_file`). No guest path leads to a host object, so a guest cannot open one by path, and a guest that has chrooted, pivoted its root, or entered new namespaces gets host objects like any other. WLK then owns the descriptor number, `dup`, `close`, fork inheritance, `CLOEXEC`, the file position, and readiness: an epoll thread wakes WLK pollers when the host descriptor becomes ready. The adapter recognises a host object by the hostfs device in WLK's `statx` of the descriptor, keeps the answer as the descriptor slot's WLK attachment (which WLK drops when the slot is closed or replaced), and serves the calls WLK cannot ([`hostops.rs`](src/hostops.rs)).

`pipe` and `pipe2` create host pipes, so a pipe end can go to a host program (a Wayland clipboard transfer); reads and writes on them are served like host stream sockets, blocking in a WLK `ppoll` and raising `SIGPIPE`. `fstat` and `statx` report their host type (a FIFO), `lseek` and positional I/O fail with `ESPIPE`, and `F_GETPIPE_SZ`/`F_SETPIPE_SZ` act on the host pipe. `memfd_create` creates a host memfd. `read`/`write`/`pread64`/`pwrite64`, `lseek`, `fstat`, and `ftruncate` go through WLK to the host memfd; `F_ADD_SEALS`, `F_GET_SEALS`, and `fallocate` act on it directly; `mmap` of it, shared or private, is a native mapping, which the tracee makes by opening `/proc/<supervisor>/fd/<n>` in an injected call. Both that reopen and the WLK file take the host descriptor's own access mode, so a read-only descriptor received from a host program maps only read-only or privately (`EACCES` for a writable shared mapping, as on Linux). `fstat` and empty-path `statx` of a memfd or another host file report the host file (its host inode, owner and times); `/proc/self/fd` links name the hostfs path, not `memfd:`.

#### Host twins

The files of the root and the volumes are host files that WLK serves through its host-backed VFS. [`twin.rs`](src/twin.rs) opens a descriptor's *host twin* when a use needs the host file itself: it reads the guest path WLK reports for the descriptor (`/proc/self/fd/<n>`), opens it below the root or volume directory that holds it with `openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS)` (WLK reports a path with its symlinks resolved, so a symlink there was swapped in afterwards) and the descriptor's access mode, and accepts it only when its host inode is the one WLK reports. A task that chrooted or pivoted its root gets no twins, since its paths are below a root the mapping does not know. A `MAP_SHARED` mapping of such a file maps its twin (an executable mapping, shared or private, fails with `EPERM` on a `noexec` WLK mount). The supervisor opens the root's and each volume's directory once and resolves twins beneath those descriptors. Shared-memory files under `/dev/shm` (glibc `shm_open`, Chromium's shared memory regions) are typically unlinked before they are mapped or passed on, so a descriptor opened there becomes a host object on the same descriptor number right after the open, while its path still names the file; from then on it behaves like a memfd. Two such descriptors of one file report the same inode, as Chromium checks.

### Native `/proc` views

WLK's procfs is mounted at `/proc` and knows virtual processes, but not the native address space. Opening `maps`, `smaps`, `smaps_rollup`, or `auxv` of the caller's own process (`/proc/self`, `/proc/thread-self`, `/proc/<own pid>`, and their `task/<tid>` forms) read-only is handled by [`procfs.rs`](src/procfs.rs): it reads the host's `/proc/<native tid>` file and returns a sealed WLK memfd with that content. The content is captured at open time, and the descriptor is a memfd rather than a procfs file. `mem` is different: the supervisor, as the tracer, opens the host's `/proc/<native tid>/mem` read-only and gives the guest that host object, so reads see the live native memory (Chromium reads ELF headers and stacks through it). Other processes' native views are not provided.

The kernel is given an internal tmpfs for `memfd_create`'s files.

### Root and volume behavior

- Default guest root is host `/`; `--root DIR` selects a host-backed WLK root.
- `--volume HOST:GUEST` mounts a host directory writable at an absolute guest path.
- `--volume HOST:GUEST:ro` marks both the host filesystem view and mount read-only.
- Repeated `--volume` options are accepted. A volume guest target is mounted with parent creation enabled; creating a missing target still requires host permission to write the selected root directory.
- Initial static program lookup is a host `execve` and is intentionally independent of the guest root. Dynamic initial launch requires the program path to map into the guest view.
- The current working directory is inherited only when it is within the selected root; otherwise it becomes `/`.
- Host file permission checks remain in effect because the host-backed VFS runs with the caller's UID.

Read-only volumes deny guest mutation through WLK. They are a VFS policy, not a host mount namespace or an OS-level read-only bind mount.

## Networking

The runner creates a WLK network stack backed by a host socket backend. The adapter translates selected Linux socket operations including `socket`, `connect`, `bind`, `listen`, `accept`/`accept4`, `sendto`, `recvfrom`, `shutdown`, socket names, socket options, and `socketpair`.

### Host devices

GPU drivers talk to the kernel through `ioctl`s on DRM devices whose structures hold pointers into the caller's memory, nested and driver-specific, so they cannot be translated one by one. [`device.rs`](src/device.rs) runs them natively instead:

- Opening a host character device the allowlist accepts, by device number, makes the supervisor open the host device and give the guest a [host object](#host-objects). DRM render nodes (major 226, minors 128 to 255) are always accepted; other devices, such as `/dev/dri/card0` for mode setting, only when named with `--host-device`. The path is resolved through WLK, then opened on the host and checked to be the same device.
- Before the guest's first `ioctl` or `mmap` on such a descriptor in a process, the supervisor puts a copy of the same open file into the tracee's own native descriptor table, at the same number as the WLK descriptor (its *twin*), and the call restarts ([`notify`](src/notify.rs)). The tracee's seccomp filter has a user-notification listener, which the supervisor takes over at the first `execve`; the supervisor injects a marker call (with a random cookie in the filter) that the filter answers with `SECCOMP_RET_USER_NOTIF`, and answers the notification with `SECCOMP_IOCTL_NOTIF_ADDFD` (`SETFD | SEND`), installing the descriptor at the WLK number, close-on-exec. The copy is the same open file, so GEM handles and events are shared. This needs `SECCOMP_ADDFD_FLAG_SEND` (Linux 5.14, or a backport: the supervisor probes the listener); without it, host devices are unavailable and the supervisor says so once. A signal that interrupts the installation abandons it: the guest's call runs again after the signal.
- With its twin in place, the `ioctl` or `mmap` runs natively and unchanged. The tracee's native soft `RLIMIT_NOFILE` is raised to its hard limit at launch, so a twin fits at a high number (the guest's own limit is WLK's). Twins follow their WLK descriptors: `close`, `close_range`, and `dup2`/`dup3` over the descriptor close the twin; twins are always close-on-exec, so an `exec` drops them and a descriptor kept across it plants its twin again; a forked child holds copies of its parent's twins at the same numbers and uses them.
- GPU buffers and fences received over a host socket (dma-bufs, sync files, DRM syncobjs, recognised by their `/proc/self/fd` names) and received DRM devices take the same path. Other devices and anonymous-inode files a host program passes (an input device, a pidfd, a userfaultfd) stay ordinary host objects, whose `ioctl`s are not run natively.
- Descriptors in `ioctl` structures are WLK numbers to the guest and native ones to the host kernel, so the calls that carry them are converted (`device::fds`): `DRM_IOCTL_PRIME_HANDLE_TO_FD`/`FD_TO_HANDLE`, `DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD`/`FD_TO_HANDLE`, `SYNC_IOC_MERGE`, `DMA_BUF_IOCTL_EXPORT_SYNC_FILE`/`IMPORT_SYNC_FILE`, `DRM_IOCTL_MODE_CREATE_LEASE` and `DRM_IOCTL_SYNCOBJ_EVENTFD`, and, by the driver `DRM_IOCTL_VERSION` names (driver `ioctl` numbers overlap), i915's `EXECBUFFER2` fences (`I915_EXEC_FENCE_IN`/`FENCE_OUT` in `rsvd2`) and amdgpu's `FENCE_TO_HANDLE` sync files. A descriptor the call takes must be a host object, whose twin is planted first. A call that creates one runs injected; the supervisor takes a copy of the new native descriptor (`pidfd_getfd`), makes it a host object, and installs it in WLK at the same number, or, when WLK uses that number, moves both to a new one and rewrites the structure. These calls do not wait, so running them synchronously does not hold up the supervisor.
- `read`, `write`, `poll` and `fstat` go to the host device like any host object.

Mesa and libdrm find devices through `/sys/dev/char` and `/sys/class/drm`; with `--root /` the guest sees the host's `/sys`, otherwise mount it with `--volume /sys:/sys:ro`. No GPU is needed for the automated check, which uses `/dev/zero` as the device; see [GPU verification](#gpu-verification) for a GPU host.

#### GPU verification

The automated tests run without a GPU. On a host with a DRM render node (`ls -l /dev/dri/renderD*`, readable by the user, usually through the `render` group), check, from simple to complex:

1. **Device enumeration and EGL.** `wlk-native eglinfo -B` (from `mesa-utils`) lists the GPU's EGL device and platform, with the same renderer string as a native run; `WAYLAND_DISPLAY` unset uses the surfaceless or GBM platform. `wlk-native vulkaninfo --summary` (from `vulkan-tools`) lists the same physical devices as natively.
2. **Rendering and buffer sharing.** Under a Wayland compositor (weston, or headless `weston --backend=headless --renderer=gl` on the same GPU), `wlk-native weston-simple-egl` and `wlk-native weston-simple-dmabuf-egl` (from `weston` demos) draw frames: the second sends dma-bufs to the compositor over `zwp_linux_dmabuf_v1`, so the PRIME export and the descriptor conversion run. On a free VT with a card node, `wlk-native --host-device /dev/dri/card0 kmscube` exercises mode setting.
3. **Chromium.** `wlk-native chrome --ozone-platform=wayland --use-gl=angle --use-angle=gl --no-sandbox --no-zygote --user-data-dir=DIR chrome://gpu` under a compositor: the page lists "Hardware accelerated" for Canvas, Compositing and WebGL, and the GL renderer is the GPU, not SwiftShader. `--enable-features=Vulkan --use-angle=vulkan` checks the Vulkan path.

Use `--trace` to see `host device call` lines for the device's `open`, the twin's planting (`-> Restart`) and the native calls (`-> Native`), and compare `ls -l /proc/<native pid>/fd` of the tracee: its twins are the WLK descriptor numbers. A refused device (`ENXIO`, or the open going to WLK) means its device number is not allowed: render nodes always are; add others with `--host-device`.

### Host sockets

WLK's AF_UNIX sockets are in-kernel. When WLK finds no listener for an AF_UNIX `connect` (`ECONNREFUSED` or `ENOENT`), [`hostsock.rs`](src/hostsock.rs) checks the address against an allowlist: `$XDG_RUNTIME_DIR/wayland-*`, `$XDG_RUNTIME_DIR/bus`, `$XDG_RUNTIME_DIR/pipewire-0`, `/run/dbus/system_bus_socket`, `/tmp/.X11-unix/X*`, abstract `@/tmp/.X11-unix/X*`, and each `--host-socket`. A relative path is made absolute against the caller's WLK working directory, as Linux resolves it. A task whose root is not the guest's root (after `chroot` or `pivot_root`) reaches no host socket. The absolute guest path is mapped to the host through the volumes and the root, then canonicalised, so the allowlist judges where symlinks and `..` really lead; a trailing `*` never matches a `/`. The supervisor opens the canonical path `O_PATH | O_NOFOLLOW`, checks again through its `/proc/self/fd` link that it is that socket, and connects through the link, so a path swapped after the check cannot redirect the connect. On a match the supervisor connects a host socket of the same type and puts it on the guest's descriptor as a [host object](#host-objects), keeping `O_NONBLOCK` and `FD_CLOEXEC`.

`read`, `write`, `readv`, `writev`, `recvfrom`, `sendto`, `shutdown`, socket names and options (so `SO_PEERCRED` reports the host peer), `FIONREAD`, and `fstat` (a socket) are served on the host socket. The guest cannot name another host destination: a second `connect`, and a `sendto` or `sendmsg` with an address, fail with `EISCONN`. A call that would block on a blocking descriptor waits in a WLK `ppoll` of it, so `poll`, `select`, and epoll on mixed WLK and host descriptors work and signals interrupt the wait. A stream write to a closed peer raises `SIGPIPE` unless `MSG_NOSIGNAL` is given. Relative socket paths are not mapped.

`sendmsg` and `recvmsg` on a host socket carry descriptors across the boundary; `sendmmsg` and `recvmmsg` are one of them per entry (with `MSG_WAITFORONE`, and `recvmmsg`'s timeout checked after each message, as Linux does). A sent `SCM_RIGHTS` descriptor must be a host object (a guest memfd, pipe end, or host socket) and goes as its host descriptor; a WLK-only descriptor (an eventfd, a WLK socket) fails the call with `EOPNOTSUPP`. A sent `SCM_CREDENTIALS` carries the supervisor's credentials, as the supervisor is the real sender. Each received descriptor becomes a host object with a new WLK descriptor, honouring `MSG_CMSG_CLOEXEC`. A received pipe or other non-regular, non-socket file is a stream: the supervisor reads and writes it through a non-blocking description it reopens through `/proc/self/fd` (the description shared with host programs keeps its flags), or after a zero-timeout readiness check when it cannot be reopened, and serves the guest's blocking calls on it as it does for host sockets. `sendmmsg` and `recvmmsg` are not served on host sockets.

Networking conventions:

- A guest client reaches a host-loopback service at `10.0.2.2`.
- A guest listener bound to wildcard or a non-loopback guest address is published on host `127.0.0.1` at the same port.
- A listener bound only to guest `127.0.0.1` remains private to the guest network.
- Host networking and name resolution are not isolated from the user running the runner.

`poll`, `select`, and epoll readiness and the `msghdr` calls work on WLK sockets. Applications requiring those APIs may receive `ENOSYS` even if their basic connect/send/receive path is supported.

## Terminal and signals

Standard input, output, and error are attached as WLK stream descriptors. A small set of terminal ioctl payloads is translated. Unsupported ioctls on a valid stream descriptor return `ENOTTY`; a closed descriptor returns `EBADF`.

An interactive static Bash can show a prompt with `-i`, but WLK Native does not currently provide a controlling terminal or full job control. Bash may report that it cannot set the terminal process group and that job control is unavailable. `+m` does not suppress Bash's startup job-control initialization. `fg`/`bg`, Ctrl-Z, Ctrl-C signal integration, and Readline terminal editing are unavailable or unverified.

Signals are decided by WLK and delivered by Linux ([`signal.rs`](src/signal.rs)). `rt_sigaction`, `rt_sigprocmask`, and `rt_sigreturn` run through WLK and then natively, so WLK's dispositions and masks mirror the native ones; the supervisor registers a placeholder WLK signal trampoline so handled signals produce WLK handler frames. `kill`, `tgkill`, `tkill`, and WLK's own signals (`SIGPIPE`, `SIGCHLD` of virtual children, timers) are generated in WLK, which interrupts a WLK call the target is parked in. Each handler frame becomes a host signal to the target's native thread. WLK keeps the handler's mask while the native handler runs; the native `rt_sigreturn` goes through WLK too, with the `uc_sigmask` its native frame restores, so mask changes a handler makes end with it. A signal WLK finds fatal is sent natively, so the task dies of it. Tasks running native code are polled through WLK's work flag.

`alarm`, `setitimer`/`getitimer` (native 64-bit `itimerval`), and the POSIX `timer_*` calls (native `sigevent`, whose 8-byte `sigval` shifts its fields) are translated to WLK timers in [`clock.rs`](src/clock.rs), and their signals are delivered the same way. `ITIMER_VIRTUAL`, `ITIMER_PROF`, and POSIX timers on CPU-time clocks return `EINVAL`, as WLK would count the supervisor's CPU time for them. WLK keeps a 32-bit `sigval`, so a pointer `sigval` such as glibc's `SIGEV_THREAD` uses does not reach the guest.

A relative `nanosleep` or `clock_nanosleep` on `CLOCK_REALTIME`, `CLOCK_MONOTONIC`, or `CLOCK_BOOTTIME` runs as an absolute WLK sleep whose deadline the supervisor keeps, like Linux's restart block: a restarted sleep continues to the same deadline, and one interrupted by a handler reports the time left in `rmtp`.

An interrupted WLK call keeps Linux's restart code until delivery decides it: `EINTR`, a restart of the syscall instruction (`SA_RESTART`, ignored signals), or, for `rt_sigsuspend`, `pause`, and `ppoll`/`pselect6`/`epoll_pwait` with a temporary mask, a native `rt_sigsuspend` with that mask so the handler runs under it. A native task killed by a signal is reported to WLK through the same fatal signal, so a guest parent's `wait` sees a signal death. Tracees run in a process group of their own and never use the terminal natively, so terminal signals reach only the supervisor. The supervisor blocks `SIGINT`, `SIGQUIT`, `SIGWINCH`, `SIGTERM`, `SIGHUP`, `SIGUSR1`, and `SIGUSR2`, reads them from a signalfd, and raises them in WLK: the first three for the foreground process group of the WLK terminal on the root's stdin (or the root's process group when it has no WLK terminal), the others for the root process, or for every remaining guest process once the root has exited. A host signal sent straight to a tracee waits while ptrace holds the task in a WLK call, so the supervisor checks parked tasks' `/proc/<tid>/status` every 20 ms and raises new pending signals in WLK, which interrupts the call; the native copy of such a signal, or of a standard signal already pending, is not sent again, so its handler runs once. Handlers see the supervisor as `si_pid` with `SI_TKILL`, not WLK's `siginfo`.

[`sys.rs`](src/sys.rs) translates `uname` (reporting the `x86_64` machine rather than WLK's own), `capget`, `sched_getaffinity`, `sysinfo`, `getrusage`, and the `prctl` options `PR_SET_NAME`/`PR_GET_NAME`, `PR_SET_PDEATHSIG`/`PR_GET_PDEATHSIG`, `PR_SET_DUMPABLE`/`PR_GET_DUMPABLE`, `PR_SET_NO_NEW_PRIVS`/`PR_GET_NO_NEW_PRIVS`, and `PR_CAPBSET_READ`. Other `prctl` options return `ENOSYS`. It also translates `getpriority`/`setpriority` and `getresuid`/`getresgid`.

The native process group/session calls are routed to WLK virtual IDs. Do not assume those virtual IDs correspond to host process groups. In particular, native `TIOCSPGRP` is not forwarded using a virtual group ID. Group stops and `SIGCONT` are not routed to native job control yet.

## Testing

The integration suite is Linux-only. The raw fixture builder compiles small freestanding x86_64 ELF programs with `CC` (default `gcc`); the fixture outputs are ignored. Tests use bounded timeouts and kill the tracee process group on hangs.

Run the baseline native smoke suite:

```sh
cargo test -p wlk-native --test smoke --locked
```

The baseline covers raw argv/exit handling, virtual `getpid`, filesystem I/O, invalid pointers, unsupported syscalls, process groups and ioctl errors, descriptor duplication and offsets, and private/shared mapping behavior. It also exercises freestanding ELF and syscall paths without a libc toolchain.

The complete suite, including the separate incoming-network listener test, is:

```sh
cargo test -p wlk-native --locked
```

### Host program acceptance

[`tests/host_programs.rs`](tests/host_programs.rs) runs installed host programs under the default root: `dash` redirections and pipelines, `python3` threads, timed waits, `subprocess`, and `selectors`, `curl` against a host listener through the gateway, a `node` script with timers and thread-pool callbacks, and `tar -czf` with its `gzip` child. Each test is skipped when its program is not on `PATH`.

```sh
cargo test -p wlk-native --test host_programs --locked
```

### Wayland acceptance

[`tests/gui.rs`](tests/gui.rs) builds a native Wayland server and a `wl_shm` client with [`build-wayland.sh`](tests/fixtures/build-wayland.sh), runs the server natively in a private `XDG_RUNTIME_DIR`, and runs the client under `wlk-native`. The client binds `wl_compositor` and `wl_shm`, draws into a memfd pool, and attaches and commits a buffer; the server checksums the pixels it reads from that buffer, which must match the client's. The test is skipped when `pkg-config` lacks `wayland-client` and `wayland-server`.

[`tests/browser.rs`](tests/browser.rs) runs headless Chromium (`--headless=new --no-sandbox --no-zygote --disable-gpu --dump-dom`) on a local page under `wlk-native` and checks that the DOM it prints shows the page script's change. Chromium's browser, renderer, utility (network, storage) and crashpad processes all run: shared memory regions, SQLite profile databases with record locks and WAL, mojo descriptor passing, and `/proc/self/mem` reads work. With a release build the DOM arrives in about 12 seconds (0.5 seconds natively). The test stops at the DOM because the supervisor does not return by itself yet (see [the native runner architecture page](../../../docs/architecture/native-runner.md#current-limitations)); it is skipped unless `WLK_CHROME` or `/opt/google/chrome/chrome` names a browser.

[`tests/gui.rs`](tests/gui.rs) also runs a headed browser: it starts weston (`--backend=headless --renderer=pixman`, kiosk shell, `--debug` for `weston-screenshooter`) on a private `XDG_RUNTIME_DIR`, runs `wlk-native chrome --ozone-platform=wayland --no-sandbox --no-zygote --disable-gpu --kiosk` on a red page, and takes screenshots until red covers most of the output ([`png_fraction.py`](tests/fixtures/png_fraction.py) decodes them with the Python standard library). Chromium draws in software through `wl_shm` buffers on host memfds and `/dev/shm` files; the page appears after about 45 seconds with a debug build. The test passes `--disable-background-networking` and `--disable-component-update` to keep the browser off the network, and runs only with `WLK_GUI_TESTS=1`; it is also skipped unless weston and `weston-screenshooter` (`WLK_WESTON`, else `PATH`), Chromium (`WLK_CHROME`) and `python3` are present. An unpacked weston needs its `WESTON_MODULE_MAP` and `LD_LIBRARY_PATH` in the environment.

```sh
cargo test -p wlk-native --test gui --locked
```

### Static libc and process fixtures

To build and run the normal static musl libc probe, provide an x86_64 musl compiler. With nixpkgs:

```sh
nix --extra-experimental-features 'nix-command flakes' shell \
  'nixpkgs#pkgsCross.musl64.stdenv.cc' -c env \
  CC=x86_64-unknown-linux-musl-gcc \
  MUSL_CC=x86_64-unknown-linux-musl-gcc \
  cargo test -p wlk-native --test smoke --locked
```

When `MUSL_CC` is available, this adds a libc-backed static program, pthread create/join, fork/wait with inherited file offsets, static and dynamic exec, filesystem lifecycle, read-only volume, and TCP/UDP loopback tests. Without the compiler, those cases are skipped rather than built from source by the test suite. The libc-backed fork/exec fixtures are built by `build.sh` when a static musl compiler is available.

The optional downloaded Bash and BusyBox binaries enable further acceptance cases:

```sh
crates/native/tests/fixtures/download-fixtures.sh
cargo test -p wlk-native --test smoke --locked
```

BusyBox checks include `echo`, `cat`, `ls`, `mkdir`, `touch`, `rm`, and `rmdir`. Bash checks include `>`, `>>`, `<`, `2>&1`, stdout restoration after a builtin, duplicated descriptor offsets, pipelines, and command substitution. See [fixtures/README.md](tests/fixtures/README.md).

### Dynamic glibc and musl matrix

The dynamic fixture builder creates the main program, a transitive `$ORIGIN` DSO chain, and a `dlopen` plugin. It exercises constructors, `dlopen`/`dlsym`/`dlclose`, pthread TLS, guest roots and volumes, missing dependencies, and hidden interpreters. The full musl-enabled suite also checks a static guest and a forked static guest executing dynamic glibc images.

The host `gcc` builds glibc fixtures. `MUSL_CC` enables the separate musl variant. To run the dynamic tests with both toolchains:

```sh
nix --extra-experimental-features 'nix-command flakes' shell \
  'nixpkgs#pkgsCross.musl64.stdenv.cc' -c env \
  CC=x86_64-unknown-linux-musl-gcc \
  MUSL_CC=x86_64-unknown-linux-musl-gcc \
  cargo test -p wlk-native --test smoke --locked dynamic_ -- --nocapture
```

To build the glibc fixture and run it with the default WLK root:

```sh
crates/native/tests/fixtures/build-dynamic.sh
cargo run -p wlk-native -- --trace \
  "$PWD/crates/native/tests/fixtures/dynamic-libs/glibc/bin/dynamic_smoke"
```

For a dynamic program under an isolated root or volume, use the corresponding integration tests; they stage the interpreter and runtime libraries at their guest-visible paths. The dynamic fixtures and generated ELF files are ignored.

### Manual Bash process probe

After downloading static Bash and BusyBox, this command checks a builtin, a subshell, a background child with `wait`, and a static external BusyBox command:

```sh
bash_bin="$PWD/crates/native/tests/fixtures/bash"
busybox_bin="$PWD/crates/native/tests/fixtures/busybox"
cargo run -p wlk-native -- --trace "$bash_bin" --noprofile --norc -c '
printf "bash builtin\n"
(printf "subshell pid=%s\n" "$BASHPID")
(printf "child pid=%s\n" "$BASHPID") & child=$!
wait "$child"
printf "before external command\n"
"$1" echo "external BusyBox"
printf "after external command\n"
' bash "$busybox_bin"
```

For a prompt attached to a PTY, force interactive mode:

```sh
cargo run -p wlk-native -- "$PWD/crates/native/tests/fixtures/bash" --noprofile --norc -i
```

Expect the job-control limitation described in [Terminal and signals](#terminal-and-signals).

## Troubleshooting

### `ENOSYS`

The syscall is outside the implemented WLK translations and the native startup allowlist, or a syscall variant is explicitly unsupported. Try `--trace` to see typed WLK calls and unsupported syscall fallbacks. The trace does not include every native operation. For process creation, check whether the program uses `clone3`, unsupported clone flags, or multithreaded `execve`.

### `ENOEXEC`

The file is not a valid bounded ELF64 little-endian x86_64 `ET_EXEC`/`ET_DYN`, has malformed program headers, or is rejected by the WLK ELF binfmt. Verify the host executable with `file` and check that it is x86_64. The CLI validates `PROGRAM` as ELF; run a shell script by launching Bash with the script as an argument. A wrong seccomp audit architecture is fatal; x32 syscall numbers return `ENOSYS`.

### `ENOENT` from a dynamic loader

Check that the dynamic main program is under `--root` or a volume, that its absolute `PT_INTERP` path exists in the guest filesystem, and that every required library is visible. For `$ORIGIN` libraries, preserve the expected guest directory layout. A dynamic initial program outside the configured guest view cannot be bootstrapped, even though an initial static program may be launched from any host path.

### `ENOTTY` or `EPERM` in a shell

`ENOTTY` means the ioctl is not in the small translated ioctl set or the inherited stdio stream is not a terminal. Bash's terminal process-group setup is not implemented, so interactive job control remains unavailable. `EPERM` may also be the correct Linux result: the root WLK task is a session leader, and `setpgid` on a session leader is rejected.

### Host permission errors

The root and volume paths are accessed with the caller's host permissions. Make sure the host user can read the executable, interpreter, libraries, and mounted files, and can write the root if WLK needs to create a missing volume target. `:ro` prevents writes through that guest mount even when the host directory itself is writable.

If startup fails at ptrace or seccomp setup with `EPERM`, check the host or container policy. Running without root does not override a policy that forbids tracing or installing filters; changing `--root` or adding a volume will not resolve that restriction.

## Source map

| File | Responsibility |
| --- | --- |
| [`src/main.rs`](src/main.rs) | CLI, WLK kernel construction, syscall translation, `BridgeMemory`, native startup allowlist, and teardown. |
| [`src/clock.rs`](src/clock.rs) | The WLK host in the host clock domain, clock and timer syscall translation. |
| [`src/platform.rs`](src/platform.rs) | ELF child startup, `no_new_privs`, seccomp filter, ptrace options/events, register access, native resume/result actions. |
| [`src/runtime.rs`](src/runtime.rs) | Same-thread ptrace event loop, local WLK future scheduling, spawn/exec/exit lifecycle. |
| [`src/scheduler.rs`](src/scheduler.rs) | Mapping native TIDs to WLK tasks, address spaces, and pending spawn approvals. |
| [`src/memory.rs`](src/memory.rs) | Stable 32-bit aliases for native addresses retained by WLK. |
| [`src/cputime.rs`](src/cputime.rs) | Tracee CPU time and fault counts from the host's `/proc`. |
| [`src/elf.rs`](src/elf.rs) | Bounded ELF validation and `PT_INTERP` discovery. |
| [`src/exec.rs`](src/exec.rs) | WLK executable lookup, loader reads, argv construction, memfd staging, and exec pointer translation. |
| [`src/mapping.rs`](src/mapping.rs) and [`src/injection.rs`](src/injection.rs) | WLK-backed private file mapping snapshots and synchronous per-TID native mapping operations. |
| [`src/fs.rs`](src/fs.rs) | Filesystem syscall translation and native `struct stat` conversion. |
| [`src/msg.rs`](src/msg.rs) | `sendmsg`/`recvmsg`/`mmsg` and native `msghdr`/`cmsghdr` layouts. |
| [`src/newfd.rs`](src/newfd.rs) | `dup*`, selected `fcntl`, `pipe`, and `pipe2`. |
| [`src/hostfd.rs`](src/hostfd.rs), [`src/hostfs.rs`](src/hostfs.rs), [`src/hostops.rs`](src/hostops.rs) | Host objects as WLK files: registry and readiness, the hostfs driver, and the calls served on host descriptors. |
| [`src/hostsock.rs`](src/hostsock.rs) | AF_UNIX connects to allowlisted host services and the socket calls on them. |
| [`src/ioctl.rs`](src/ioctl.rs) | Bounded terminal ioctl layouts. |
| [`src/poll.rs`](src/poll.rs) | Readiness syscalls and their native timeout and sigmask layouts. |
| [`src/net.rs`](src/net.rs) | Linux socket ABI translation and host-backed WLK networking configuration. |
| [`src/signal.rs`](src/signal.rs) | Signal mirroring into WLK, native delivery of WLK signals, and interrupted-call restarts. |
| [`src/sys.rs`](src/sys.rs) | `uname`, `capget`, `sched_getaffinity`, `sysinfo`, `getrusage`, priorities, real/effective/saved ids, and a `prctl` subset with their native layouts. |
| [`src/procfs.rs`](src/procfs.rs) | Native `/proc/self` memory views as WLK memfd snapshots. |
| [`src/sync.rs`](src/sync.rs) and [`src/wait.rs`](src/wait.rs) | Supported futex/TID calls and virtual child wait status conversion. |
| [`src/volumes.rs`](src/volumes.rs) | CLI volume parsing and WLK host-directory mounts. |
| [`tests/smoke.rs`](tests/smoke.rs), [`tests/network_listener.rs`](tests/network_listener.rs), [`tests/host_programs.rs`](tests/host_programs.rs), [`tests/external_signals.rs`](tests/external_signals.rs), [`tests/host_socket.rs`](tests/host_socket.rs), [`tests/gui.rs`](tests/gui.rs), [`tests/browser.rs`](tests/browser.rs) | Bounded integration tests for raw syscalls, libc, process lifecycle, filesystems, mappings, dynamic images, and network behavior. |
| [`tests/fixtures/README.md`](tests/fixtures/README.md) | Fixture source/build/download instructions and optional binary details. |

For limitations beyond this guide, see [the native runner architecture page](../../../docs/architecture/native-runner.md#current-limitations).
