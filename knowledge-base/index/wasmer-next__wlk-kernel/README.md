# Crate Index: `wlk-kernel` (`vendor/wasmer-next/wlk/crates/kernel`)

- **Source tree:** `wasmer-next` · **Files:** `192` · **Lines:** `162918` · **Functions:** `7127` (`1929` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/acct.rs` | 332 | 12 (3) | `locks` | BSD process accounting (`kernel/acct.c`, `CONFIG_BSD_PROCESS_ACCT_V3`): `acct(2)` names a |
| `src/aio.rs` | 1063 | 48 (12) | `locks` | Linux native asynchronous I/O (`fs/aio.c`): `io_setup`, `io_destroy`, `io_submit`, |
| `src/binfmt_misc.rs` | 835 | 41 (4) | `locks`, `panics` | binfmt_misc (`fs/binfmt_misc.c`): formats of executables registered at run time, by a |
| `src/cgroup/cpu.rs` | 509 | 32 (20) | `panics` | The `cpu` and `io` controllers' state of a cgroup (`kernel/sched/core.c`'s `cpu_files`, |
| `src/cgroup/fs.rs` | 1021 | 53 (6) | `locks`, `panics` | The `cgroup2` filesystem: a kernfs view of the hierarchy (`kernel/cgroup/cgroup.c`'s |
| `src/cgroup/mod.rs` | 1864 | 127 (86) | `locks`, `panics` | Control groups, version 2 (`kernel/cgroup/cgroup.c`, `Documentation/admin-guide/cgroup-v2.rst`): |
| `src/cgroup/tasks.rs` | 278 | 11 (9) | `panics` | What the hierarchy's files do with tasks: list them (`css_task_iter`), move them |
| `src/chrdev.rs` | 369 | 27 (2) | — | Character devices: the drivers behind device nodes, found by device number when a node is |
| `src/command/context.rs` | 314 | 24 (18) | — | File operations and exec as the task that owns a virtual command. |
| `src/command/fs.rs` | 247 | 23 (3) | `panics` | Stable, read-only inodes for virtual commands and their parent directories. |
| `src/command/mod.rs` | 135 | 10 (7) | — | The boot-time registry of host images and the filesystem that exposes them. |
| `src/command/run.rs` | 96 | 1 (1) | — | Drive a host command at the same signal boundaries as a guest image. |
| `src/coredump.rs` | 1012 | 33 (13) | `locks`, `panics` | Core dumps (`fs/coredump.c`, `fs/binfmt_elf.c`'s `elf_core_dump`): a process killed by a |
| `src/cputime.rs` | 407 | 19 (11) | `locks` | Process accounting and the timers on CPU clocks, after Linux's `kernel/sched/cputime.c`, |
| `src/cred.rs` | 1035 | 71 (33) | `panics` | Credentials (`struct cred`): the real, effective, saved and filesystem ids, the supplementary |
| `src/descriptors.rs` | 246 | 10 (9) | `locks` | Generic descriptor custody. Rights and every other attachment policy belong to callers. |
| `src/devinet.rs` | 242 | 7 (4) | — | IPv4's configuration of a network namespace's interfaces (`net/ipv4/devinet.c`), as |
| `src/entry.rs` | 559 | 23 (6) | `locks` | Syscall entry (`syscall_trace_enter`): what the kernel does with a call before it runs it, |
| `src/epoll.rs` | 836 | 40 (8) | `locks` | epoll, as Linux's `fs/eventpoll.c`. |
| `src/eventfd.rs` | 161 | 8 (3) | `locks` | Event counters, as Linux's `fs/eventfd.c`. |
| `src/fasync.rs` | 719 | 41 (24) | `locks` | Signal-driven I/O, as Linux's `fs/fcntl.c`: whom an open file's I/O signals go to (its |
| `src/file.rs` | 1022 | 95 (64) | `mmap-cow`, `locks`, `panics` | What an object needs to know about the call it serves: the open file's status flags as the |
| `src/fs/attr.rs` | 634 | 29 (19) | — | Metadata syscalls: `statx`, `statfs`, access checks, ownership, modes, times and extended |
| `src/fs/bootstrap.rs` | 133 | 1 (1) | `panics` | Trusted process creation with a private filesystem namespace and preinstalled files. |
| `src/fs/dnotify.rs` | 338 | 24 (4) | `locks` | dnotify (`fs/notify/dnotify/dnotify.c`): `F_NOTIFY` on a directory's open file makes the |
| `src/fs/fanotify.rs` | 2041 | 57 (12) | `locks`, `panics` | fanotify (`fs/notify/fanotify`): groups are descriptors with an event queue and marks on |
| `src/fs/fhandle.rs` | 236 | 5 (2) | — | `name_to_handle_at` and `open_by_handle_at` (`fs/fhandle.c`): argument decoding and the |
| `src/fs/fifo.rs` | 158 | 9 (2) | — | Named pipes (`fs/pipe.c`'s `fifo_open`): opening a FIFO inode attaches an end of the pipe |
| `src/fs/fileattr.rs` | 211 | 8 (3) | — | Inode flags and extended attributes of files (`fs/file_attr.c`): the `FS_IOC_GETFLAGS`, |
| `src/fs/fsopen.rs` | 546 | 18 (5) | `locks`, `panics` | Filesystem contexts (`fs/fsopen.c`, `fs/fs_context.c`): `fsopen` makes a context for a new |
| `src/fs/inotify.rs` | 577 | 24 (3) | `locks`, `panics` | inotify (`fs/notify/inotify`): instances are descriptors with an event queue; watches are |
| `src/fs/io.rs` | 1453 | 60 (38) | — | Data syscalls on open files (`fs/read_write.c`, `fs/readdir.c`, `fs/sync.c`, `fs/open.c`). |
| `src/fs/lock.rs` | 375 | 12 (5) | — | `flock`, the `fcntl` record-lock commands and leases (`fs/locks.c`). |
| `src/fs/mod.rs` | 1238 | 54 (45) | `mmap-cow`, `locks`, `panics` | Filesystem syscalls: argument decoding and per-process state around `wlk_vfs`, which |
| `src/fs/mount.rs` | 1118 | 48 (22) | `locks`, `panics` | The `mount` family of syscalls (`fs/namespace.c`): `mount`, `umount2`, `pivot_root` and |
| `src/fs/path.rs` | 336 | 14 (14) | — | Namespace syscalls (`fs/namei.c`) and the working directory, root and umask (`fs/open.c`, |
| `src/fs/quota.rs` | 161 | 3 (2) | — | `quotactl` / `quotactl_fd`, fs/quota/quota.c. Tmpfs has no block device, so it is |
| `src/fs/splice.rs` | 586 | 17 (6) | `panics` | `splice`, `tee` and `vmsplice` (`fs/splice.c`). Pipes hold bytes rather than pages here, so |
| `src/fs/statmount.rs` | 460 | 11 (2) | `panics` | `statmount` and `listmount` (`fs/namespace.c`): a mount's attributes and the mounts of a |
| `src/fuse/control.rs` | 272 | 19 (2) | `locks` | fs/fuse/control.c: connection discovery, waiting requests and abort. |
| `src/fuse/dev.rs` | 818 | 32 (11) | `locks`, `panics` | Request transport: fs/fuse/dev.c, fuse_dev_do_read/write and request_wait_answer. |
| `src/fuse/fs.rs` | 1244 | 73 (4) | `mmap-cow`, `locks`, `panics` | Filesystem operations, following fs/fuse/{inode,dir,file,xattr,readdir}.c. |
| `src/fuse/mod.rs` | 361 | 14 (2) | `mmap-cow`, `locks` | Linux FUSE (fs/fuse/{dev,inode,dir,file,xattr,readdir,control}.c). |
| `src/fuse/poll.rs` | 47 | 5 (5) | — | fs/fuse/file.c:fuse_file_poll and fuse_notify_poll_wakeup. |
| `src/fuse/wire.rs` | 40 | 7 (7) | `panics` | Private byte protocol from include/uapi/linux/fuse.h. These records never cross a |
| `src/futex/syscalls.rs` | 413 | 14 (6) | `panics` | The futex2 calls (`kernel/futex/syscalls.c`): `futex_wake`, `futex_wait`, `futex_waitv` and |
| `src/futex.rs` | 1792 | 82 (10) | `locks`, `panics` | Futexes (`kernel/futex`): wait queues keyed by the futex word, as `get_futex_key` names it. |
| `src/ident.rs` | 1163 | 60 (49) | `panics` | Process identity: ids, credentials and capabilities, sessions and process groups, the task |
| `src/io_uring/kbuf.rs` | 356 | 12 (9) | `mmap-cow`, `panics` | Provided buffers (`io_uring/kbuf.c`): legacy lists and retained user/MMAP rings. |
| `src/io_uring/mod.rs` | 1380 | 47 (11) | `mmap-cow`, `locks`, `panics` | io_uring (`io_uring/*.c`): `io_uring_setup`, `io_uring_enter` and `io_uring_register`. |
| `src/io_uring/ops.rs` | 3101 | 63 (14) | `panics` | Requests: submission (`io_init_req`, links, drains), issue of each operation, arming on a |
| `src/io_uring/register.rs` | 454 | 11 (3) | `panics` | `io_uring_register` (`io_uring/register.c`, `rsrc.c`, `eventfd.c`): registered files and |
| `src/io_uring/retirement.rs` | 118 | 3 (1) | `panics` | Concrete owners of this submission, destroyed after its outer submit guard. |
| `src/io_uring/rsrc.rs` | 311 | 9 (7) | `panics` | Fixed resources and direct descriptors (`io_uring/rsrc.c`, `filetable.c`). |
| `src/io_uring/tctx.rs` | 334 | 18 (14) | `locks` | A task's io_uring context (`io_uring/tctx.c`, `cancel.c`): the rings it submitted to, whose |
| `src/ioctl.rs` | 269 | 7 (5) | `panics` | `ioctl`: the requests every descriptor understands, then the object's own. |
| `src/ipc/mod.rs` | 414 | 28 (25) | `locks`, `panics` | System V IPC and POSIX message queues (`ipc/`): semaphore sets, message queues, shared memory |
| `src/ipc/mqueue.rs` | 870 | 40 (18) | `locks`, `panics` | POSIX message queues (`ipc/mqueue.c`): `mq_open`, `mq_unlink`, `mq_timedsend`, |
| `src/ipc/mqueuefs.rs` | 443 | 36 (8) | `locks` | The `mqueue` filesystem (`ipc/mqueue.c`): one instance per IPC namespace, whose root holds |
| `src/ipc/msg.rs` | 487 | 13 (5) | `locks`, `panics` | System V message queues (`ipc/msg.c`): `msgget`, `msgsnd`, `msgrcv` and `msgctl`. |
| `src/ipc/sem.rs` | 635 | 18 (8) | `locks`, `panics` | System V semaphore sets (`ipc/sem.c`): `semget`, `semop`/`semtimedop`, `semctl` and |
| `src/ipc/shm.rs` | 637 | 22 (10) | `locks` | System V shared memory (`ipc/shm.c`): `shmget`, `shmat`, `shmdt` and `shmctl`. |
| `src/ipc/sysctl.rs` | 110 | 3 (2) | — | IPC namespace limits (`ipc/ipc_sysctl.c:ipc_sysctls`). Syscalls and procfs use |
| `src/kcmp.rs` | 160 | 9 (1) | `panics` | `kcmp` (kernel/kcmp.c): whether two tasks share a kernel resource, for checkpointing tools |
| `src/keys.rs` | 1866 | 56 (11) | `locks`, `panics` | The key retention service (`security/keys`): keys of the `user`, `logon` and `keyring` |
| `src/landlock.rs` | 895 | 40 (14) | `locks`, `panics` | Landlock (`security/landlock`): unprivileged sandboxing. A process builds a ruleset (an |
| `src/lib.rs` | 4994 | 380 (17) | `mmap-cow`, `dlopen`, `locks`, `panics` | The kernel: tasks, processes, credentials, signals, namespaces, IPC, memory, terminals, pseudo |
| `src/loader.rs` | 414 | 26 (0) | `unsafe`, `panics` | Loader coordination only: wasm compilation, instances and initialization stay in exec/dylink. |
| `src/lsm.rs` | 283 | 18 (4) | `panics` | The Linux security modules this kernel has, as `lsm_list_modules`, `lsm_get_self_attr`, |
| `src/memfd.rs` | 152 | 6 (3) | `mmap-cow` | Anonymous memory files (`memfd_create`) and file seals, as Linux's `mm/memfd.c`. |
| `src/mm/cachestat.rs` | 63 | 1 (1) | — | `cachestat` (mm/filemap.c `filemap_cachestat`). The kernel keeps no page cache apart from the |
| `src/mm/mseal.rs` | 40 | 1 (1) | — | `mseal` (mm/mseal.c). Sealing marks areas `VM_SEALED`, which only a 64-bit kernel has: on a |
| `src/mm/process_vm.rs` | 159 | 5 (1) | — | `process_vm_readv` and `process_vm_writev` (mm/process_vm_access.c): copies between the |
| `src/mm/retained.rs` | 987 | 41 (17) | `unsafe`, `mmap-cow`, `locks`, `panics` | Registration references to pages (`io_uring/memmap.c:io_create_region/io_pin_pages`). |
| `src/mm/shared.rs` | 829 | 51 (39) | `mmap-cow` | File-backed mappings and shared memory in a linear memory that has no MMU. |
| `src/mm.rs` | 3867 | 167 (69) | `mmap-cow`, `locks`, `panics` | The program break, anonymous and file mappings inside the guest's linear memory. |
| `src/net/if_ioctl.rs` | 742 | 23 (2) | `panics` | Interface and route `ioctl`s on sockets, what `ifconfig` and `route` use: `dev_ioctl` |
| `src/net/packet.rs` | 514 | 20 (12) | `locks`, `panics` | AF_PACKET sockets over the optional backend uplink frame transport. |
| `src/net/provider.rs` | 113 | 1 (1) | `locks`, `panics` | Namespace-pinned optional provider controls for the v1 adapter. This private ioctl |
| `src/net/sctp.rs` | 208 | 6 (3) | `panics` | The SCTP socket options the socket layer serves itself (`net/sctp/socket.c`): those that |
| `src/net/vsock.rs` | 2104 | 117 (35) | `locks`, `panics` | `AF_VSOCK` sockets (`net/vmw_vsock/af_vsock.c`), stream and seqpacket, with the transports a |
| `src/net.rs` | 3155 | 101 (35) | `locks`, `panics` | The socket syscalls, as Linux's `net/socket.c`: descriptor handling, guest struct decoding |
| `src/netlink/diag.rs` | 951 | 28 (1) | `panics` | The `NETLINK_SOCK_DIAG` requests (`net/core/sock_diag.c`): socket dumps for `ss`, from the |
| `src/netlink/generic.rs` | 191 | 2 (1) | `panics` | The only registered generic family: nlctrl (net/netlink/genetlink.c: |
| `src/netlink/rtnl.rs` | 1083 | 50 (17) | `panics` | The `NETLINK_ROUTE` requests (`net/core/rtnetlink.c`, `net/ipv4/devinet.c`, |
| `src/netlink.rs` | 2030 | 95 (18) | `locks`, `panics` | `AF_NETLINK` routing, socket diagnostics, generic control, uevent and user sockets. |
| `src/ns.rs` | 1391 | 51 (32) | `locks`, `panics` | Namespaces (`kernel/nsproxy.c`): which mount tree, host names, IPC objects, network, pids, |
| `src/nsfs.rs` | 353 | 32 (6) | `locks` | The namespace filesystem (`fs/nsfs.c`), mounted nowhere: one inode per namespace, which the |
| `src/ntp.rs` | 507 | 17 (9) | — | The NTP state of the machine's wall clock, after Linux's `kernel/time/ntp.c` without PPS |
| `src/pid.rs` | 623 | 45 (34) | `locks`, `panics` | Pids and pid namespaces (`kernel/pid.c`, `kernel/pid_namespace.c`). |
| `src/pipe.rs` | 1212 | 71 (34) | `locks`, `panics` | Anonymous pipes, as Linux's `fs/pipe.c`, with a byte buffer instead of page slots. |
| `src/poll.rs` | 404 | 11 (6) | `panics` | `ppoll` and `pselect6`, as Linux's `fs/select.c`, plus the timeout and temporary signal |
| `src/posix_timer.rs` | 805 | 42 (19) | `locks` | POSIX interval timers, after Linux's `kernel/time/posix-timers.c` and, for the CPU-time |
| `src/printk.rs` | 695 | 36 (12) | `locks`, `panics` | The kernel log (`kernel/printk/printk.c`): a ring of records the kernel's messages go to, |
| `src/process.rs` | 3383 | 104 (58) | `locks`, `panics` | Processes, after Linux's `kernel/fork.c`, `kernel/exit.c`, `fs/exec.c` and the process-group |
| `src/procfs/introspect.rs` | 351 | 13 (11) | — | The `/proc/<pid>` files that look into a process's scheduling, memory, I/O, OOM score and |
| `src/procfs/mod.rs` | 623 | 34 (5) | `locks`, `panics` | The process filesystem (`fs/proc`): the kernel's live state as files, following |
| `src/procfs/node.rs` | 2097 | 53 (4) | `panics` | The nodes of the process filesystem: what each name is, its inode number, metadata, |
| `src/procfs/sysnet.rs` | 906 | 45 (2) | — | `/proc/sys/net` (`net/sysctl_net.c`, `net/ipv4/devinet.c`'s and `net/ipv6/addrconf.c`'s |
| `src/procfs/text.rs` | 2045 | 56 (8) | `panics` | The contents of the process filesystem's files, in the formats of `fs/proc` and |
| `src/pseudo.rs` | 280 | 19 (4) | `locks` | Filesystems mounted nowhere, which give the objects behind pipes, sockets and event |
| `src/ptrace.rs` | 1591 | 49 (34) | `locks`, `panics` | Process tracing (kernel/ptrace.c): who may look into or attach to another process |
| `src/reboot.rs` | 134 | 5 (3) | `locks` | `reboot` (`kernel/reboot.c`, `reboot_pid_ns` in `kernel/pid_namespace.c`). |
| `src/resource.rs` | 387 | 20 (15) | — | Resources and accounting: resource limits, usage and times, `sysinfo`, entropy and |
| `src/restart.rs` | 77 | 2 (2) | `panics` | `restart_syscall` (`kernel/signal.c`, `restart_block`): how a call that a signal interrupted |
| `src/rseq.rs` | 162 | 5 (1) | — | Restartable sequences (`kernel/rseq.c`): a thread registers an area where the kernel keeps |
| `src/sched.rs` | 1591 | 87 (25) | `panics` | The scheduler interface, after Linux's `kernel/sched/syscalls.c` and the priority half of |
| `src/seccomp/notify.rs` | 362 | 11 (4) | `locks` | Seccomp user notifications (`SECCOMP_RET_USER_NOTIF`): a filter installed with |
| `src/seccomp.rs` | 831 | 33 (14) | `panics` | Secure computing (`kernel/seccomp.c`): strict mode and classic BPF filters over every |
| `src/signal.rs` | 3791 | 216 (124) | `locks`, `panics` | Signals, after Linux's `kernel/signal.c`: generation into per-task and per-thread-group |
| `src/signalfd.rs` | 233 | 10 (1) | `panics` | Signal descriptors, as Linux's `fs/signalfd.c`: reading one dequeues pending signals in its |
| `src/socket.rs` | 562 | 32 (17) | `locks`, `panics` | The socket layer every family shares, as Linux's `struct sock` generic parts: the |
| `src/startup.rs` | 140 | 6 (4) | — | The initial process block `startup_get` writes: what Linux puts on a new process's stack. |
| `src/stdio.rs` | 261 | 17 (4) | `locks` | The open files behind descriptors 0, 1 and 2. Each host stream looks like a pipe, with an |
| `src/sync.rs` | 136 | 16 (3) | `locks`, `panics` | Locks that a host panic does not wedge. The execution layer catches a panic in a syscall and |
| `src/sysctl.rs` | 219 | 7 (3) | `panics` | Integer sysctls kept in one table (`kernel/sysctl.c`, `proc_dointvec_minmax`): each has its |
| `src/sysfs.rs` | 454 | 27 (2) | `panics` | The sysfs filesystem (`fs/sysfs`), as far as the network goes: the interfaces of one network |
| `src/taint.rs` | 30 | 2 (2) | — | The kernel's taint flags (`kernel/panic.c`), as `/proc/sys/kernel/tainted` shows them. |
| `src/tests/access.rs` | 333 | 22 (0) | `mmap-cow`, `panics` | The kernel's copies against the page map: a copy that touches a page the address space has |
| `src/tests/acct.rs` | 346 | 23 (0) | `locks`, `panics` | BSD process accounting (`kernel/acct.c`): `acct(2)` and the `acct_v3` records exits write. |
| `src/tests/aio.rs` | 651 | 41 (6) | `mmap-cow`, `locks`, `panics` | Linux AIO: the ring `io_setup` maps, requests that complete in `io_submit`, polls that |
| `src/tests/cgroup.rs` | 1194 | 41 (0) | `locks`, `panics` | Control groups v2: the `cgroup2` filesystem, migration and its rules, the `pids` |
| `src/tests/clocks.rs` | 546 | 24 (0) | `locks`, `panics` | The machine's clocks: a wall clock the machine owns (`clock_settime`, `clock_adjtime`), the |
| `src/tests/command.rs` | 308 | 10 (0) | `locks`, `panics` | — |
| `src/tests/coredump.rs` | 551 | 22 (0) | `mmap-cow`, `locks`, `panics` | Core dumps (`fs/coredump.c`): `core_pattern`, `RLIMIT_CORE`, `coredump_filter`, the |
| `src/tests/cred.rs` | 652 | 23 (4) | `locks`, `panics` | Credentials and the machine's identity: who processes run as, what root may do that others |
| `src/tests/entry.rs` | 365 | 15 (0) | `panics` | Ready bodies still run within syscall entry, including its cancellation scope. A call no |
| `src/tests/fs.rs` | 3903 | 136 (0) | `unsafe`, `mmap-cow`, `locks`, `panics` | Filesystem syscalls on open files and paths: `openat2` scoping, locks, allocation, copies, |
| `src/tests/fuse.rs` | 2304 | 76 (0) | `mmap-cow`, `locks`, `panics` | FUSE tests use a daemon driving the guest device descriptor, with no host FUSE dependency. |
| `src/tests/futex.rs` | 940 | 37 (0) | `panics` | Priority-inheritance futexes between the threads of one process, and wasm's atomic wait |
| `src/tests/install.rs` | 94 | 4 (0) | `panics` | `Kernel::install_file`: the embedder's own open files in a task's descriptor table. |
| `src/tests/introspect.rs` | 1199 | 56 (8) | `mmap-cow`, `locks`, `panics` | Looking at and into other processes: `kcmp`, `pidfd_getfd`, Yama's ptrace scope and |
| `src/tests/io_uring.rs` | 5185 | 140 (0) | `mmap-cow`, `panics` | io_uring as liburing drives it: rings mapped from the ring file, SQEs written to them, |
| `src/tests/ipc.rs` | 1236 | 59 (6) | `locks`, `panics` | Pipes, eventfd, poll, select and epoll. |
| `src/tests/jobctl.rs` | 543 | 24 (0) | `asyncify`, `locks`, `panics` | Job control: group stops and SIGCONT, how a parent hears of them, and orphaned process |
| `src/tests/keys.rs` | 991 | 39 (0) | `locks`, `panics` | Keys: add_key, request_key and keyctl over the user, logon and keyring types, the special |
| `src/tests/landlock.rs` | 862 | 45 (0) | `unsafe`, `panics` | Landlock: rulesets, path-beneath rules over the VFS, network ports, scopes and inheritance. |
| `src/tests/loader.rs` | 1051 | 39 (0) | `unsafe`, `mmap-cow`, `dlopen`, `locks`, `panics` | — |
| `src/tests/loader_stop.rs` | 248 | 7 (0) | `unsafe`, `panics` | — |
| `src/tests/lsm.rs` | 96 | 3 (0) | `panics` | The LSM syscalls and securityfs: capabilities, Yama and Landlock are listed, and none keeps |
| `src/tests/mapped.rs` | 1413 | 67 (5) | `unsafe`, `mmap-cow`, `locks`, `panics` | Shared objects whose pages the memory shows itself: `MAP_SHARED \| MAP_ANONYMOUS` memory, |
| `src/tests/mapping.rs` | 999 | 48 (2) | `mmap-cow`, `locks`, `panics` | File mappings: private copies, shared mappings kept coherent with the file, and `mmap`'s |
| `src/tests/memfd.rs` | 261 | 15 (0) | `mmap-cow`, `panics` | memfd_create and file seals. |
| `src/tests/mount.rs` | 1698 | 67 (0) | `panics` | Mount namespaces, the `mount` family of syscalls and `/proc/<pid>/mountinfo`. |
| `src/tests/net/admission.rs` | 163 | 14 (0) | `locks`, `panics` | Optional native bind admission driven through actual kernel syscalls. |
| `src/tests/net/readback.rs` | 443 | 26 (0) | `locks`, `panics` | Optional peer-only UDP readback through the actual kernel and canonical Net. |
| `src/tests/net/switch/fleet.rs` | 135 | 7 (0) | `panics` | The mutable guest bytes travel with the network. Kernel handles stay put. |
| `src/tests/net/switch.rs` | 561 | 21 (0) | `panics` | One kernel per machine on the same socket-level switch. No host uplink. |
| `src/tests/net.rs` | 3152 | 114 (2) | `locks`, `panics` | The socket syscalls against a small in-test network implementing the vnet traits. |
| `src/tests/ns.rs` | 2200 | 75 (1) | `locks`, `panics` | Namespaces: `/proc/<pid>/ns`, nsfs files and their `NS_GET_*` requests. |
| `src/tests/pidns.rs` | 1175 | 52 (0) | `panics` | Pid namespaces: pids per namespace and their reuse, the namespace's init, signals and waits |
| `src/tests/printk.rs` | 327 | 11 (0) | `panics` | The kernel log (`kernel/printk/printk.c`): `syslog(2)`, `/dev/kmsg`, `/proc/kmsg` and their |
| `src/tests/proc.rs` | 1978 | 68 (2) | `mmap-cow`, `asyncify`, `locks`, `panics` | fork: clone and clone3 without `CLONE_VM`; the kernel's init. |
| `src/tests/procfs.rs` | 1818 | 57 (0) | `mmap-cow`, `panics` | `/proc` and the character devices: magic links, the pseudo inodes behind pipes and event |
| `src/tests/ptimer.rs` | 1245 | 75 (0) | `locks`, `panics` | POSIX timers, CPU clocks and process accounting, on a host with real clocks and threads so |
| `src/tests/ptrace.rs` | 2144 | 44 (0) | `mmap-cow`, `panics` | ptrace at the level of syscalls and signals: attaching, ptrace stops and what wait reports of |
| `src/tests/pty.rs` | 528 | 27 (0) | `locks`, `panics` | Pseudo-terminals: a pair from `/dev/ptmx` with its slave's node in `/dev/pts`, the bytes |
| `src/tests/record.rs` | 242 | 4 (0) | `panics` | End-to-end recording through kernel dispatch and actual pipe copies. |
| `src/tests/sched.rs` | 547 | 15 (0) | `panics` | The scheduler interface: per-thread attributes, thread ids as targets, inheritance, and the |
| `src/tests/sctp.rs` | 574 | 19 (0) | `panics` | SCTP through the socket syscalls: records, `SOL_SCTP` options read in and out, control |
| `src/tests/seccomp.rs` | 970 | 34 (0) | `panics` | seccomp: strict mode, filters and their actions at syscall entry, inheritance and TSYNC. |
| `src/tests/sigio.rs` | 1203 | 52 (0) | `locks`, `panics` | Signal-driven I/O: an open file's owner (`F_SETOWN` and kin, the socket `ioctl`s), `O_ASYNC` |
| `src/tests/signal.rs` | 1932 | 83 (1) | `asyncify`, `panics` | Signals: the alternate stack, `RLIMIT_SIGPENDING`, the parent-death signal, pidfds, and how |
| `src/tests/slack.rs` | 463 | 20 (0) | `locks`, `panics` | Observe timer ranges without wall-clock timing: Linux hrtimer_nanosleep, |
| `src/tests/stdio.rs` | 210 | 11 (0) | `locks`, `panics` | Host stdio: readiness, `O_NONBLOCK` and signals on descriptor 0. |
| `src/tests/sysctl.rs` | 407 | 16 (0) | `panics` | The integer sysctls, `/proc/sys/kernel/random`, `fs.file-nr`, `vm.drop_caches`, |
| `src/tests/sysvipc.rs` | 620 | 19 (0) | `panics` | SysV semaphores, message queues and shared memory, and POSIX message queues, between the |
| `src/tests/task.rs` | 2705 | 83 (3) | `panics` | Task lifetime: the work flag, releasing tasks, `de_thread`, faults and `restart_syscall`. |
| `src/tests/timerfd.rs` | 308 | 23 (0) | `locks`, `panics` | Timer descriptors and sets of the realtime clock (`TFD_TIMER_CANCEL_ON_SET`), on a host |
| `src/tests/tty.rs` | 1306 | 76 (0) | `locks`, `panics` | Terminals: the host's console as a process's controlling terminal, its line discipline as |
| `src/tests/userns.rs` | 1235 | 54 (0) | `mmap-cow`, `panics` | User namespaces: making them, their id maps through `/proc`, ids as each namespace sees |
| `src/tests/watch_queue.rs` | 468 | 7 (0) | `panics` | Notification pipe UAPI and watch-list lifetimes (kernel/watch_queue.c, fs/pipe.c). |
| `src/tests.rs` | 963 | 58 (1) | `unsafe`, `mmap-cow`, `locks`, `panics` | The kernel driven from plain Rust, with no wasm engine involved. |
| `src/thread.rs` | 1592 | 57 (43) | `locks`, `panics` | Threads: `clone` for the thread case (through the `thread-spawn` extension), thread groups, |
| `src/time.rs` | 630 | 31 (25) | — | Clocks, sleeps and their timespec conversions, after Linux's `kernel/time/posix-timers.c` |
| `src/timekeeping.rs` | 814 | 63 (12) | `locks`, `panics` | The machine's wall clock, after Linux's `kernel/time/timekeeping.c`: `CLOCK_REALTIME` is the |
| `src/timer.rs` | 556 | 45 (11) | `locks`, `panics` | Kernel timers, after Linux's hrtimers: every armed timer of the machine sits in one queue |
| `src/timerfd.rs` | 382 | 18 (3) | `locks`, `panics` | Timer descriptors, as Linux's `fs/timerfd.c`. |
| `src/tty/console.rs` | 422 | 22 (17) | `locks` | The host's console: a terminal whose device is a pair of host byte streams, such as the |
| `src/tty/devpts.rs` | 371 | 21 (7) | `locks` | The pty filesystem, Linux's devpts (`fs/devpts/inode.c`), mounted at `/dev/pts`: `ptmx`, |
| `src/tty/ioctl.rs` | 415 | 5 (2) | — | A terminal's `ioctl`s (`tty_ioctl`, `tty_jobctrl_ioctl`, `n_tty_ioctl`, `tty_mode_ioctl` |
| `src/tty/jobctl.rs` | 361 | 24 (18) | `locks` | Job control's side of terminals (`tty_jobctrl.c`): the controlling terminal a session |
| `src/tty/ldisc.rs` | 1039 | 63 (21) | `panics` | The line discipline, Linux's `n_tty` (`drivers/tty/n_tty.c`): what a terminal does with the |
| `src/tty/mod.rs` | 753 | 43 (13) | `locks` | Terminals: a device's bytes through the line discipline to readers, writers' bytes through |
| `src/tty/pty.rs` | 507 | 29 (22) | `locks` | Pseudo-terminals: Linux's Unix98 ptys (`drivers/tty/pty.c`). |
| `src/uidgid.rs` | 25 | 0 (0) | — | Kernel ids (`include/linux/uidgid.h`): the uids and gids the kernel stores and compares, |
| `src/unix/gc.rs` | 361 | 19 (9) | `locks` | Files in flight in `SCM_RIGHTS` messages and the collection of Unix sockets that only such |
| `src/unix.rs` | 2601 | 115 (44) | `locks`, `panics` | Unix domain sockets, as Linux's `net/unix/af_unix.c`: a kernel facility of their own, not |
| `src/userns.rs` | 958 | 68 (36) | `locks`, `panics` | User namespaces (`kernel/user_namespace.c`, `kernel/ucount.c`): how the ids a guest names |
| `src/watch_queue.rs` | 304 | 21 (12) | `locks`, `panics` | Linux kernel/watch_queue.c: whole-record notification pipes and object watch lists. |
| `src/work.rs` | 302 | 22 (15) | `panics` | Work the execution layer does for a task on its next return to the guest: Linux's thread info |
| `src/yama.rs` | 126 | 9 (6) | `locks`, `panics` | Yama (security/yama/yama_lsm.c): the machine-wide `kernel.yama.ptrace_scope`, which limits |
