# SEC-22 · Linux host outer jail (seccomp-bpf + Landlock)

## Problem

SEC-22 asks for a second wall around the Linux host process that runs Wasm guests. The Wasm sandbox is the first wall. If a bug in the runtime, a compiler, or a host function lets a guest run native code or misuse a host call, nothing today stops the worker process from starting `/bin/sh`, reading `/etc/shadow` or SSH keys, opening a TCP socket, calling `ptrace`, mounting file systems or loading kernel modules. The register row says "Not Implemented" with no code locations.

## What exists today (files read on this branch, base `56c0e45f09`)

- `benchmarks/omniworld/engine/src/main.rs::main` (line 3571) routes `--chronolab` to `incident.rs::serve` (line 174). This is the Linux worker from INF-02a. It reads one JSON command per line from stdin and writes replies to stdout. It needs no network.
- `incident.rs::serve` makes a private 0700 scratch directory inside `UNIFIED_OMNI_SCRATCH` with `tempfile`, then builds the worker. `world_fixture.rs::build` (line 19) reads the WASIX Python module, root file system and wheels from `UNIFIED_OMNI_FIXTURES` and writes compiled code into the scratch directory.
- `benchmarks/omniworld/deploy/slurm.sh` starts the worker with `env -i` through `srun`, directly or inside Apptainer with `--containall`. `Apptainer.def` and `static_worker.py` build a static GNU Linux binary.
- INF-01 (restricted Kubernetes) has no code on this branch. The capability row only points at `bench4_locked_servers_and_crashes.py`, a macOS `sandbox-exec` test.
- SEC-12 used macOS `sandbox-exec` only. SEC-08 (`wlk-policy`) controls what a guest can see inside the sandbox. Neither restricts the host process itself on Linux.
- Searching the tree for `seccomp`, `landlock`, `PR_SET_NO_NEW_PRIVS` and `prctl` finds no host jail anywhere in `vendor/wasmer-engine`, `vendor/wasmer-next` or `benchmarks`.

## What the runtime needs from the kernel

Read from source on this branch:

- **JIT code:** `vendor/wasmer-engine/lib/vm/src/mmap.rs` and the `region` crate use `mmap`, `mprotect` and `munmap`. Cranelift output is written into read-write memory, then made read-execute. The code never needs a page that is writable and executable at the same time on Linux. That lets the filter refuse `PROT_WRITE | PROT_EXEC` together, which is a cheap extra hardening step (W^X).
- **Traps:** `lib/vm/src/trap/` installs `SIGSEGV`, `SIGBUS`, `SIGILL` and `SIGFPE` handlers with `sigaction` and an alternate stack with `sigaltstack`. Returning from a handler uses `rt_sigreturn`. Rust's `abort` raises `SIGABRT` with `tgkill` on its own process.
- **Threads:** Rust `std::thread` and Rayon use `clone` (glibc 2.34+ tries `clone3` first and falls back to `clone` on `ENOSYS`), plus `futex`, `set_robust_list`, `rseq`, `sched_getaffinity`, `sched_yield`, `madvise` and `munmap` for stacks.
- **Linux CoW (CHK-11 / CHK-12a / ENG-15):** `lib/vm/src/cow_memory/linux.rs` calls `memfd_create(MFD_CLOEXEC | MFD_ALLOW_SEALING)`, `ftruncate`, `pwrite64`, `fcntl(F_ADD_SEALS)`, `mmap(MAP_PRIVATE | MAP_FIXED)` and `madvise`. `cow_memory/linux/dirty.rs` reads `/proc/self/pagemap`. Without it the dirty-page rewind falls back to a full copy, so the jail must offer read access to `/proc/self`.
- **Files:** the compile cache and snapshots use `openat`, `read`, `write`, `pread64`, `pwrite64`, `fstat`/`statx`/`newfstatat`, `getdents64`, `mkdirat`, `unlinkat`, `renameat2`, `ftruncate`, `fsync`, `flock`. `tempfile` uses `getrandom`.
- **No `userfaultfd`:** no code on this branch calls `userfaultfd` or `UFFDIO_*`. The jail can deny it.
- **No signals between processes:** `Store::interrupter()` uses an atomic flag, not a signal.
- **No process creation:** the worker never forks or runs programs. WASIX `proc_fork` runs inside the same process.

## How other projects do it

- **Firecracker jailer + `seccompiler`**: a per-thread allowlist compiled to classic BPF. Unknown calls end the process (`SIGSYS`). Argument checks guard `ioctl`, `mmap` and `socket`. The jailer also uses namespaces, cgroups and `chroot`, which need root. We cannot use those here because SEC-12 forbids privileged setups.
- **Landlock (kernel docs and the `landlock` Rust crate by the Landlock maintainers)**: path-based access control for unprivileged processes. Version probing with `LANDLOCK_CREATE_RULESET_VERSION`. Rights that the kernel does not know are removed from the request ("best effort"). Strict callers can refuse to run.
- **Chromium seccomp-bpf sandbox and minijail**: allowlists with `SIGSYS` for unknown calls, `EPERM` or `ENOSYS` for calls that libraries may probe, and `clone` flag checks that only allow thread creation. Both answer `clone3` with `ENOSYS` so glibc falls back to `clone`, whose flags BPF can read.
- **gVisor**: runs its own kernel in user space and puts a tight seccomp filter on the host side. Too large to adopt, but it confirms the pattern of a small host allowlist.
- **systemd `SystemCallFilter=` and `NoNewPrivileges=`**: allowlists by group. The default action kills the process. `SystemCallErrorNumber=` turns it into an error instead.
- **Docker's default seccomp profile**: blocks `mount`, `unshare`, `setns`, `bpf`, `keyctl`, `ptrace`, `*_module`, `kexec_*`, `io_uring_*`, `userfaultfd` and others for unprivileged containers.

## Choice of dependencies

Options compared:

1. **`landlock` crate + `seccompiler` crate.** Both are well maintained. `seccompiler` only builds for Linux, so its BPF output cannot be unit tested on the macOS development host. Both crates would add new third-party code (`enumflags2`, `thiserror`, and serde parts for `seccompiler`) to the worker's trusted code and to the shared lock files that another agent is editing at the same time.
2. **`libseccomp` C library.** Needs a C library in the static worker build and the guest image. Rejected.
3. **Direct `libc` system calls with a small BPF builder (chosen).** The worker already depends on `libc 0.2.191`. The whole jail is a few hundred lines, can be read in one sitting by an auditor, and adds zero new crates. The BPF builder is portable Rust, so the program is built and checked on macOS with a tiny BPF interpreter in the unit tests. On Linux the same tests also compare our syscall number table with `libc::SYS_*` for the build target. The Landlock code follows the kernel documentation and the version table of the official crate: probe the ABI, drop rights the kernel does not know, refuse to continue in strict mode.

The cost of option 3 is that we own the correctness of the BPF program. We reduce that risk with the interpreter tests, cross-checked syscall numbers, and real escape attempts on a real Linux kernel.

## Design

A new standalone crate `vendor/wasmer-engine/lib/outer-jail` (`wasmer-outer-jail`). It has its own empty workspace table, so the shared `vendor/wasmer-engine/Cargo.toml` and `Cargo.lock` stay untouched.

- `OuterJailPolicy`: read-only paths, read-write paths, `NetworkMode` (`None`, `UnixOnly`, `Tcp { bind, connect }`), `Enforcement` (`Strict` or `BestEffort`), `ViolationAction` (`KillProcess` default, `Errno`, `Log`), `allow_proc_self`, `deny_write_execute`, `require_single_thread`.
- `apply(&policy) -> Result<JailReport, JailError>` runs once at startup, before any guest code and before other threads exist:
  1. check that the process has one thread (Landlock only restricts the calling thread and its later children);
  2. `prctl(PR_SET_NO_NEW_PRIVS, 1)`;
  3. Landlock: probe the ABI, build the handled rights for that ABI, add `path_beneath` rules (file-only rights for non-directories), add TCP port rules when ABI ≥ 4, add scoping when ABI ≥ 6, then `landlock_restrict_self`. Strict mode fails if Landlock is missing, if a path is missing, or if TCP port limits need ABI 4 and the kernel is older. Best-effort mode records a warning and continues;
  4. seccomp: install the filter with `SECCOMP_FILTER_FLAG_TSYNC`.
- Seccomp program:
  - check `seccomp_data.arch` first. A wrong architecture ends the process. On x86-64 also refuse the x32 ABI bit;
  - allow about 120 named calls the runtime needs. Hot calls come first. The kernel's seccomp cache (Linux 5.11+) skips the program for calls that are always allowed;
  - argument checks: `clone` must include `CLONE_THREAD | CLONE_VM` and no namespace flags; `clone3` returns `ENOSYS`; `kill` and `tgkill` only target our own process ID; `prlimit64` only targets process 0 or ourselves; `prctl` only allows naming threads and memory areas; `ioctl` only allows `TCGETS`, `FIONBIO`, `FIOCLEX`, `FIONCLEX` and `FIONREAD`; `socket` depends on the network mode and returns `EACCES` otherwise; `mmap`, `mprotect` and `pkey_mprotect` with write and execute together return `EACCES`;
  - **default action: end the process (`SECCOMP_RET_KILL_PROCESS`).** A worker that reaches an unknown call is either broken or compromised. Killing removes the attacker's foothold, avoids letting malicious code probe the filter, and makes the fault obvious to the scheduler. Firecracker, Chromium and systemd make the same choice. `EPERM` is offered as a debugging option, and `Log` lets an operator profile a new workload without blocking.
- Non-Linux targets compile the policy and BPF code. `apply` returns `JailError::Unsupported` with the target OS, so a caller cannot believe it is jailed when it is not.
- Worker entry point: `wasmer8-omniworld --chronolab --jail` (strict) or `--jail=best-effort`. Read-only: `UNIFIED_OMNI_FIXTURES` and `/proc/self`. Read-write: the private scratch directory only. Network: none. The jail is applied after the scratch directory exists and before any fixture is read.

## Test plan

- Unit tests on any host: policy validation, BPF layout, and an interpreter that runs the generated program for every listed call, every argument rule, wrong architecture and x32.
- Linux tests in a real kernel (Debian 6.1 ARM64 under Apple's hypervisor, plus Debian 6.1 x86-64 under QEMU emulation for the second syscall table): each escape attempt runs in a fresh child process that applies the jail and then tries `execve("/bin/sh")`, opening `/etc/shadow`, reading a file outside the allowed directories, writing outside the read-write directory, `socket(AF_INET)`, `ptrace`, `mount`, `unshare`, `setns`, `bpf`, `init_module`, `keyctl` and more. The parent records the exact signal or errno.
- Workloads under the jail: a Cranelift-compiled Forge-1M style guest, file I/O in the scratch directory, Linux CoW fork, rewind and dirty-page rewind, and the WASIX CPython 3.13 ChronoLab worker with SQLite if the guest can hold the fixtures.
- Strict mode refuses to start when the kernel boots without Landlock (`lsm=` without `landlock`). Best-effort mode continues with seccomp only.

## Expected blast radius

- New crate only, plus a small opt-in flag in the omniworld worker. Default launches are unchanged.
- Risk: a call the runtime needs but the list lacks ends the jailed worker. The kill is loud, and the escape and workload tests are meant to find these before anyone relies on the jail.
- Not covered: a kernel bug in an allowed call, `/proc/self` reads of our own memory, and named UNIX socket connections (Landlock only scopes these from ABI 6).
