# SEC-22 · Linux outer jail for the worker process

An opt-in second wall around the Linux process that runs Wasm guests. Before any guest code runs, the worker gives up the right to gain privileges, limits itself with Landlock to its fixtures (read) and its private scratch directory (write), and installs a system call allow list that ends the process on anything else. Nothing changes for launches that do not pass `--jail`.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | The jail allocates one fixed filter of 356 instructions and a handful of file descriptors that it closes. It refuses writable-and-executable mappings, which the JIT never needs. Linux guest PSS and RSS for the live workload were 17,451,008 and 17,453,056 bytes without the jail and 17,405,952 and 17,408,000 bytes with it. A jailed worker cannot remove its own scratch directory because that needs a right on the read-only parent, so the launcher must clean it up. |
| Determinism and branch isolation | Isolation | Forge outputs, file bytes, copy-on-write images and all Python worker replies had one SHA-256 each across jailed and unjailed processes. All 20,004 rewinds per side used the dirty-page path through /proc/self/pagemap, which the jail keeps readable. |
| Security and escape surface | Security | 49 escape attempts on ARM64 and 51 on x86-64 were blocked as root and as uid 65534 on Debian 6.1 kernels. Strict mode refuses to start without Landlock. Not covered: a kernel bug in an allowed call, reads of the process's own memory through /proc/self, file metadata (stat) outside the allowed directories, and Landlock TCP port rules and scoping, which need ABI 4 and 6 and were not exercised on this ABI 2 kernel. The allow list was derived by reading the runtime source and by running real workloads, not by an outside audit. |
| Cross platform parity | Platform | Linux x86-64 and ARM64 use separate checked system call tables. macOS and other targets compile the policy code and apply() returns Unsupported, so a caller cannot believe it is jailed. All timings are from an ARM64 guest under Apple's hypervisor. x86-64 ran under emulation for correctness only. No physical Linux host was used. |
| Compiler tier compatibility | Compiler | Workloads ran under Cranelift, including JIT compile, artifact cache write and load, and the full WASIX CPython worker. LLVM and Singlepass were not run under the jail. They use the same mmap and mprotect pattern, but that is an expectation, not a measurement. |
| Api and abi stability | Compatibility | A new standalone crate with its own workspace table. The shared engine manifest and lock file are unchanged. The worker gains an optional second argument, --jail or --jail=best-effort. Launches without it behave as before, and an unknown option exits with status 2. |
| Hot path latency impact | Latency | apply() took 213,541 / 274,500 / 306,791 ns at p50 / p95 / p99 across 200 fresh processes. Guest episode time was 41,375 / 150,208 / 234,375 ns without the jail and 41,084 / 144,125 / 224,666 ns with it. Copy-on-write rewind was 5,417 / 7,167 / 10,333 ns and 5,833 / 7,625 / 10,375 ns. Python turns were 39,334,292 / 104,870,250 / 209,303,542 ns and 30,283,000 / 66,539,459 / 101,737,917 ns. The host was heavily loaded by other jobs during the run (load average above 50 on 16 cores), so differences of this size in either direction are noise. The Python worker comparison has two processes per side and should be repeated on a quiet machine. |
| Clean revertability | One focused branch on an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff applied in reverse cleanly against the branch tip. |

## Test coverage

- 15 unit tests and 1 doctest passed. The matrix binary confirmed apply() returns Unsupported off Linux.
- Unit tests and the escape matrix passed on ARM64 and x86-64 Linux 6.1 as root and as uid 65534. The no-Landlock kernel checks passed. All six correctness checks passed.
- No findings. Linux targets were not linted because the only toolchain with Clippy has no Linux standard library installed. The Linux release builds of the crate compiled without warnings.
- Formatting passed.
- Built. --chronolab --jail on macOS stops with a clear Unsupported message. An unknown option exits with status 2.
- The branch reverses cleanly.

## Comparison with other jails

Measured in one ARM64 guest (Linux 6.1.0-50-arm64 aarch64) with bubblewrap 0.8.0-2+deb12u1 and firejail 0.9.72-2 from Debian, each set up for the same job: read-only fixtures, one writable directory, no network, no extra privileges. Startup is the time to launch a process that does nothing, 200 launches per row in mirrored order. The host load average was about 29 during the run.

| Jail | Run as | Escape attempts stopped | Normal operations working | Startup p50 / p95 / p99 |
| --- | --- | --- | --- | --- |
| none | root | 24 of 45 | 0 of 11 | 0.15 ms / 0.26 ms / 0.38 ms |
| wasmer-outer-jail | root | 49 of 49 | 12 of 12 | 0.37 ms / 0.48 ms / 0.74 ms |
| bubblewrap | root | 30 of 49 | 10 of 11 | 1.06 ms / 1.55 ms / 2.71 ms |
| firejail | root | 30 of 49 | 11 of 11 | 37.96 ms / 43.47 ms / 46.57 ms |
| none | uid 65534 | 24 of 45 | 11 of 11 | 0.17 ms / 0.35 ms / 0.54 ms |
| wasmer-outer-jail | uid 65534 | 49 of 49 | 12 of 12 | 0.38 ms / 0.52 ms / 0.77 ms |
| bubblewrap | uid 65534 | 31 of 49 | 10 of 11 | 1.18 ms / 1.68 ms / 2.64 ms |

- Our jail stopped every attempt and added about 0.22 ms to startup. bubblewrap added about 0.91 ms and firejail about 37.8 ms.
- bubblewrap ships no system call filter, so calls such as `ptrace`, `keyctl`, `unshare` and writable-and-executable memory went through: `read_proc_1_environ`, `list_root_dir`, `write_outside`, `symlink_in_rw`, `socket_inet`, `socket_inet6`, `socket_netlink`, `socket_unix`, `ptrace_traceme`, `unshare_user`, `keyctl`, `setuid_root`, `pidfd_open`, `fork_libc`, `kill_init`, `kill_parent`, `mmap_rwx`, `mprotect_rwx`, `prctl_set_dumpable`. One attempt (`ptrace_attach_parent`) froze its own sandbox and was ended by the 20 second watchdog.
- firejail's default filter is a deny list. As root it let through: `open_etc_shadow`, `list_root_dir`, `write_outside`, `symlink_in_rw`, `socket_inet`, `socket_inet6`, `socket_netlink`, `socket_unix`, `ptrace_traceme`, `unshare_user`, `keyctl`, `setuid_root`, `pidfd_open`, `fork_libc`, `kill_init`, `kill_parent`, `mmap_rwx`, `mprotect_rwx`, `prctl_set_dumpable`.
- **Read the list, not only the count.** A namespace jail can let an attempt succeed harmlessly inside its own namespaces. `kill_init` and `kill_parent` only reach the sandbox's own processes, sockets open but have no network to reach, and `write_outside` and `list_root_dir` act on the sandbox's private view of the disk. These are counted as not stopped because the matrix checks whether the call was refused.
- **Where the others are stronger.** bubblewrap hides `/etc/shadow` completely, including its metadata, which our jail does not (the one "normal operation" it fails is our own documented limit). Namespace jails also give the worker its own process and mount view, which ours does not.
- With no jail, the four attempts that would kill or trace the test runner itself were not run, and the unjailed root run destroys its guest, so its normal-operation count means nothing.
- **Not measured:** firejail as an unprivileged user (it refused to start in this minimal guest), nsjail and minijail (not packaged for Debian 12; building them needs protobuf, libnl and libcap development packages that were not part of the approved download), the Firecracker jailer and gVisor.

## Not done

- **Not yet shown to be the best available.** It beats bubblewrap and firejail on attempts refused and on startup cost, but nsjail, minijail, the Firecracker jailer and gVisor are unmeasured, so the status stays Implemented.
- Timings were taken on a heavily loaded host. Repeat on a quiet machine before quoting an overhead figure.
- LLVM and Singlepass were not run under the jail. No physical Linux host was used. Clippy was not run for Linux targets.
- Landlock TCP port rules (ABI 4) and scoping (ABI 6) are implemented but untested, because the test kernels provide ABI 2.
