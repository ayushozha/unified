# Compatibility

WASIX v2 aims at compatibility with Linux userspace, within what WebAssembly
allows:

- **Application code** written for Linux should build for `wasm32-wasixv2` and
  behave as on Linux most of the time.
- **Low-level code** (libc, language runtimes, crates such as mio and tokio) is
  ported to wasm32 explicitly, and sees Linux's ABI: its syscalls, struct
  layouts, errno values and their precedence.
- **Programs built for WASIX v1 or WASI preview 1** keep running through the
  [v1 adapter](wasix1-adapter.md#current-limitations), without the kernel
  knowing about v1.

How the kernel follows Linux is in [Kernel](kernel.md#principles), and the ABI
in [Guest ABI](abi-and-codegen.md#shape-of-the-abi). This page lists where the
result differs from Linux. Native Linux ELF programs are not WASIX guests; the
experimental [`wlk-native`](native-runner.md) runner runs them over the same
kernel.

## Where Wasm limits compatibility

Each row is a known gap and the behaviour chosen for it. Memory semantics are
detailed in [kernel.md](kernel.md#memory); fork and signals in
[execution.md](execution.md).

| Area | Limit | Behaviour |
| --- | --- | --- |
| Async signals | Only a kill interrupts a guest between syscalls (Unix `sys` engine) | Delivered on return from the next syscall; see [execution.md](execution.md#current-limitations-of-interruption) |
| Atomic wait instructions | `memory.atomic.wait` sleeps in the engine's queue | Signals and `FUTEX_WAKE` do not end it, a kill does (Unix `sys` engine); libc2's own waits use `SYS_futex` and are unaffected |
| Fork | No copy-on-write of written pages; the Wasm call stack is outside linear memory | Asyncify configuration only, not from signal handlers. Memory is copied eagerly (on Linux hosts only the pages the parent wrote; the instantiated image is shared copy-on-write), except mapped shared objects, which the child shares. Other configurations get `ENOSYS` |
| `mprotect`, guard pages | Linear memory has no page protection | Protections are not enforced on guest accesses, though kernel copies honour them (`EFAULT`). Exceptions: the host's read-only guard over the first 64 KiB of stack-first programs, and shared mappings that may never be written, which the host maps read-only |
| Executable memory, JIT | Wasm code cannot be generated inside the guest | `PROT_EXEC` mappings fail with `EACCES` |
| `MAP_FIXED` | Wasm memory only grows at the end | Works over pages `brk` and `mmap` handed out and past the end of memory; the image's own pages cannot be replaced (`EINVAL`) |
| Shared file mappings | No MMU, so no page can be shared with the page cache | `memfd_create` and `/dev/shm` files on Linux hosts: shared mappings are the file's own pages in every process; pages past end of file read zero instead of raising `SIGBUS`. Other files, and every file on other hosts: copies synchronised at `msync`, `munmap`, exit and around the process's own I/O on the file |
| Shared memory between processes | Wasm modules cannot share part of a memory; the host can place shared pages in a memory only on Unix with the sys backend | Coherent on Linux and macOS hosts: `MAP_SHARED` anonymous memory and SysV segments are host shared memory, across fork too, and futexes in them work between processes. Elsewhere `MAP_SHARED` anonymous memory stays private to its process, SysV attachments are copies synchronised at `shmat`, `shmdt`, `msync` and IPC syscalls, and futexes work only within a process. Pages `mremap` grows past its object read zero instead of raising `SIGBUS` |
| Pinned file pages | There is no page cache to pin | Pages pinned for long-term I/O (io_uring fixed buffers) are copies for most files. Writable pins of ordinary file mappings are accepted, unlike Linux's `mm/gup.c`. After a copied shared mapping is unmapped, fixed-buffer writes go to the copy, not the file |
| Registered io_uring buffers | A non-shared linear memory has no cross-process handle | Shared linear memories (all libc-built guests) retain the registering process's pages for inherited-ring fixed I/O. For non-shared memories, fixed I/O and provided-buffer selection from another address space return `EFAULT` |
| Host memory copies | A host copy is not atomic with guest stores | `process_vm_readv`/`writev` and `/proc/<pid>/mem` are atomic with respect to unmapping and protection changes; ordinary syscall copies can race a concurrent `munmap` or `mprotect` |
| `ptrace` | No registers or instructions a tracer could see or step | Syscall-level tracing as in `kernel/ptrace.c`: attach, seize, interrupt, listen, all stop kinds, `PTRACE_GET_SYSCALL_INFO` and `PTRACE_SET_SYSCALL_INFO` (instruction pointer 0, the shadow stack pointer), `PEEK`/`POKE` of linear memory. `PEEKUSR`, `POKEUSR`, `GETREGSET`, `SETREGSET` and `SINGLESTEP` fail with `EIO`. A module not built with libc has an unshared memory: `PEEK`/`POKE` fail with `EIO`, `process_vm_readv`/`writev` with `EFAULT`, `/proc/<pid>/mem` reads `EIO` |
| Syscall user dispatch | No per-syscall instruction address | `PR_SET_SYSCALL_USER_DISPATCH` returns `EINVAL`, as with the feature compiled out |
| Architecture, core scheduling, memory merging prctls | No architecture registers, physical cores, KSM or speculation controls | Return `EINVAL`, as on a kernel built without them |
| Allocation and reclaim prctls | No guest reclaim or THP allocator | `PR_SET_IO_FLUSHER`, MDWE, `PR_SET_THP_DISABLE` and futex-hash state follow Linux but are advisory |
| Scheduling | The host schedules guest threads | Policies, priorities, nice values and affinity are kept, checked and reported per thread, but advisory; no real-time guarantees |
| Native binaries | Only Wasm is executable | `execve` of an ELF file is `ENOEXEC` unless a registered `binfmt_misc` format handles it |
| Kernel crypto | No in-kernel crypto engine | `AF_ALG` is `EAFNOSUPPORT`; `NETLINK_CRYPTO` is `EPROTONOSUPPORT` |
| Network frames | The network works at the socket level ([networking.md](networking.md)) | `AF_PACKET` frame I/O needs backend support. TUN/TAP, fragmentation and packet-level netfilter are unavailable. Raw and ping ICMP work on the message network |
| Device hotplug | No hotplug producer | `NETLINK_KOBJECT_UEVENT` group 1 can be bound, but no messages arrive |
| Filesystem error notifications | Filesystems have no error reporter | `FAN_FS_ERROR` marks are accepted; no events are generated, since Linux too reports only explicit filesystem errors |
| Host filesystem timestamps | The host OS stamps writes in mapped host directories | Those stamps use the host's clock; `clock_settime` and NTP affect only explicit guest timestamps and virtual filesystems |

### Miscellaneous Linux interfaces

- `/proc/<pid>/attr/{current,prev,exec,fscreate,keycreate,sockcreate}` (and the per-thread
  paths) exist with Linux modes. No LSM provides labels, so reads and permitted writes return
  `EINVAL`; writes to another task's files are refused first (`fs/proc/base.c`).
- `fchroot` shares `chroot`'s root and permission machinery and accepts ordinary descriptors,
  `O_PATH` included. The `FD_FAILFS_ROOT` descriptor returns `EBADF`, since there is no failfs.
- `rseq_slice_yield` returns zero, because a guest is never granted a slice extension;
  `PR_RSEQ_SLICE_EXTENSION` returns `EINVAL` and registration never advertises it.
- `process_mrelease` discards an exiting address space's private pages, keeps shared mappings
  for writeback, and refuses live users or a pending core dump. A remote address space with no
  attached memory handle returns `EAGAIN`, since the kernel cannot reach a non-shared Wasm
  memory from another task.

## Recording, snapshots and journals

Embedders can export syscall and application events through `wlk-record`.
The `wlk-checkpoint` host API coordinates embedder-supplied world state with a paused
virtual switch. It does not automatically checkpoint every kernel resource. WASIX v2
has no checkpoint import, and the v1 adapter's `proc_snapshot` returns
`NOTSUP` (see
[Guest ABI](abi-and-codegen.md#recording-replay-and-checkpointing)). The legacy
journal, its CLI commands and `wasmer run` snapshot options are gone; old
journal formats are not read.

## Not supported

- WASIX v1 wasm64 (`wasix_64v1`) modules: the kernel's address spaces are
  32-bit.
- Executable memory (`PROT_EXEC`), native binaries and kernel modules.
- Fork outside the asyncify configuration, and from signal handlers.
- Dynamic linking of asyncify modules, and `RTLD_DEFAULT` and `RTLD_NEXT`
  lookups ([execution.md](execution.md#dynamic-linking)).
- WebC v1 containers, which fail with an unsupported-format error. WebC v2 and
  v3 are read; the facade converts a v2 container to v3 in memory
  (`lib/wasix/runtime/src/package.rs`), since the registry still serves v2 files for
  packages published before v3.
- In `wasmer run`: `--enable-async-threads`, `--enable-cpu-backoff`, a
  non-package `--entrypoint`, `--invoke` of anything but `_start`, and
  `--coredump-on-trap`. A trap kills the process with its signal, and the kernel
  writes a Linux-style [core file](kernel.md#core-dumps) as for any
  core-dumping signal; there is no Wasm coredump. Other SDK, CLI and C API
  limits are in [SDK and CLI](sdk-and-cli.md#current-limitations).

## Platform gaps

| Host | Gap |
| --- | --- |
| Windows | No host networking: `wlk-vnet-host` is Unix-only, so the SDK's `Network::host()` and `NetworkPolicy::Host` return `CapabilityUnavailable`, and `wasmer run`, which always asks for `Native`, cannot run WASIX programs ([networking.md](networking.md#current-limitations)). No host directory mounts ([filesystems.md](filesystems.md#host-directories)) and no low guard page |
| macOS | Host directories need macOS 13 or later; no native export handles, unnamed files or hard links there ([filesystems.md](filesystems.md#host-directories)). memfd and `/dev/shm` files are not host shared memory |
| Non-Linux | Fork copies the whole memory (no `/proc/self/pagemap`), and the instantiated image is not shared copy-on-write ([execution.md](execution.md#fork)) |
| Non-Unix | No host shared memory: shared mappings and SysV segments are synchronised copies, and futexes in them work only within a process ([kernel.md](kernel.md#shared-and-file-mappings)) |
| Browser | See [browser.md](browser.md) |
