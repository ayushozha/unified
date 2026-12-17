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

## Not done

- **No market comparison yet.** The jail has not been measured against nsjail, bubblewrap, minijail, Firecracker's jailer or gVisor. Until it is, this feature is implemented and proven correct, not shown to be the best available.
- Timings were taken on a heavily loaded host. Repeat on a quiet machine before quoting an overhead figure.
- LLVM and Singlepass were not run under the jail. No physical Linux host was used. Clippy was not run for Linux targets.
- Landlock TCP port rules (ABI 4) and scoping (ABI 6) are implemented but untested, because the test kernels provide ABI 2.
