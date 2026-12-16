# Filesystems

The WASIX v2 kernel has one VFS. It owns every path, permission and ownership
decision; filesystem drivers only store data. Mounts are the only way to compose
filesystems: an overlay is a filesystem like any other, not a second composition
mechanism.

| Crate (`wlk/crates/…`) | Package | Role |
| --- | --- | --- |
| `vfs` | `wlk-vfs` | Mount trees, path walk, inode and name caches, permissions, locks, change notification, the driver traits |
| `vfs-mem` | `wlk-vfs-mem` | Memory filesystem (tmpfs): the default writable root, `/tmp`, `/dev`, `/dev/shm`, memfd |
| `vfs-host` | `wlk-vfs-host` | Passthrough to a host directory (Linux and macOS 13+) |
| `vfs-overlay` | `wlk-vfs-overlay` | Writable upper layer over read-only lower layers, after Linux overlayfs |
| `vfs-package` | `wlk-vfs-package` | Read-only view of a webc package volume or of in-memory files |
| `vfs-web` | `wlk-vfs-web` | Browser provider protocol over any driver ([README](../../wlk/crates/vfs-web/README.md)) |
| `kernel` | `wlk-kernel` | Filesystems that expose kernel state: procfs, sysfs, cgroup2, pipefs/sockfs/anon_inodefs, devpts, mqueue, FUSE, ... |

The kernel depends on `wlk-vfs` only, never on a concrete driver. The
embedding facade (`lib/wasix/runtime`, package `wasix-runtime`) picks the drivers and builds
the initial mount tree. See [kernel.md](kernel.md) for the rest of the kernel and
[overview.md](overview.md) for the dependency rules.

## The VFS and driver split

`wlk-vfs` follows Linux's `fs/namei.c`, `fs/open.c`, `fs/attr.c`,
`fs/utimes.c` and `fs/xattr.c`, including their error precedence. The kernel only
decodes syscall arguments, keeps per-process state (root, working directory,
umask) and per-task credentials, and calls `Vfs`. Drivers never see paths, `.`,
`..`, symlink resolution, credentials or permission checks: they get single names
in a directory they already returned, and objects of their own filesystem.

The driver traits live in `wlk/crates/vfs/src/driver.rs` and are async
throughout (`async_trait(?Send)`):

- `Filesystem` is a superblock: `info()` (statfs magic, `name_max`, read-only,
  device, whether names are stable), `root()`, `statfs`, `sync`, and optional
  hooks for mount options (`show_options`), `d_path` names (`dname`), quotas and
  export handles (`encode_fh`, `fh_to_node`).
- `Node` is Linux's inode plus `inode_operations`: `ino`, `file_type`,
  `getattr`/`setattr`, `lookup`, `create`, `create_open`, `create_unnamed`,
  `link`, `unlink`, `rmdir`, `rename` with flags, `readlink`/`get_link`, `open`,
  extended attributes, inode flags, and an optional `permission` override.
- `Handle` is `file_operations` for an opened object: positional `read_at` and
  `write_at`, atomic `append`, `sync`, `allocate`, `set_size`, `seek_hole`,
  `readdir` with resumable cookies, `poll`, and mapping hooks.

The contract a driver keeps:

- **Identity.** `Node::ino` is the object's identity within its filesystem. The
  VFS keeps one inode per number, so two nodes with one number must be one object;
  a driver spanning several devices folds the device into the number. `Attr::dev`
  names a driver device other than the filesystem's, which the VFS shows as an
  anonymous device of its own.
- **Timestamps.** Drivers keep the times their own operations imply (a write
  stamps `mtime` and `ctime`, a new entry stamps the parent), as Linux filesystems
  do in their inode operations. Explicit changes arrive through `setattr`.
- **Directory cookies** resume a read while entries come and go, and stay below
  2^31 so a 32-bit `telldir` holds them. The VFS adds `.` and `..` at positions 0
  and 1, as tmpfs's `simple_offset` readdir does.
- **Creation opens.** An `open` that creates its file gets the access it asked
  for whatever the new file's mode (`FMODE_CREATED`), so the driver creates and
  opens in one step (`create_open`, and `create_unnamed` for `O_TMPFILE`, after
  `->atomic_open` and `->tmpfile`). `ftruncate` goes through the handle
  (`set_size`), so it needs the descriptor's write access and never the mode bits.
- **Devices.** The VFS opens FIFOs and device nodes without a handle: the kernel
  attaches the pipe bound to the inode (`fifo_open`) or the character device
  driver the node's number names (`chrdev_open`), and `ENXIO` when there is none.
  Opening a socket inode is `ENXIO`.

### Open files

`vfs::File` is the filesystem part of an open file description (path, handle,
lock owner). The kernel's `OpenFile` holds it with the position and status flags;
dropping the last reference is the last close. Every other open file (a pipe, a
socket, an eventfd) also has a path, as Linux's `f_path`: the FIFO or device node
it was opened through, or an inode on a filesystem mounted nowhere (see
[Kernel filesystems](#kernel-filesystems)). That is why `fstat`, `/proc/<pid>/fd`
names, fd-based metadata calls and reopening a pipe need no special cases per
object type.

### File handles

`name_to_handle_at` and `open_by_handle_at` follow `fs/fhandle.c`
(`wlk/crates/kernel/src/fs/fhandle.rs`, `wlk/crates/vfs/src/export.rs`). A driver
with export operations encodes its own handles and finds the object again while it
exists (`ESTALE` once it is gone); the memory filesystem does, as tmpfs. Host
directories on Linux wrap native export handles; decoding reopens a candidate name
beneath the pinned mapped root with `openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS)`
and verifies inode identity, so a handle cannot escape the mapping, and needs the
host process's `CAP_DAC_READ_SEARCH`. Other filesystems give only identifiers that
are never decoded (`AT_HANDLE_FID`, fanotify's), made from the inode number and
`Node::generation`. Guest-side decoding needs `CAP_DAC_READ_SEARCH`, or the
relaxed model of `may_decode_fh` for directories.

### Name observations

A driver may be unable to pin an object it can still describe: on macOS, an
unprivileged process cannot hold a descriptor to a mode-000 file it may `lstat`.
For that case `Node::lookup_entry` (and `observe_entry`) can return
`LookupEntry::Observation` instead of a pinned node: attributes sampled for one
name in one directory, for the current operation only. The VFS uses observations
for pathname metadata and access checks (`stat`, `access`, the final component of
a walk) and for the parent/name checks of `unlink` and `rename`. It never puts
them in the inode or dentry caches, locks, leases, export handles or descriptor
tables. Anything that needs a persistent object must acquire a real one
(`open_existing`, `lookup_search` for directories) or fail. An observation's inode
number is informational and proves no identity. Every driver except the macOS
host driver uses the default, which always pins. Overlay selection refuses to
derive whiteout, opacity or protection state from an observation (`EACCES`).

## Mounts, names and path walking

### Mount tree and namespaces

A `Mount` is a superblock plus the dentry its tree starts at (a filesystem root,
or any directory for a bind mount) and per-mount flags (read-only, nosuid, nodev,
noexec, atime, nosymfollow). Mounting on a covered place mounts on the root of the
topmost mount there (`where_to_mount`). The embedder builds the initial tree with
`Vfs::mount` and `Vfs::bind_mount`.

One table holds every mount of the VFS (`wlk/crates/vfs/src/mount.rs`), keyed by
the mount and dentry it is attached on, with each mount's namespace beside it.
Mounts are never shared between namespaces (`copy_mnt_ns` copies them), so a walk
crosses mounts without knowing its namespace.

- `Vfs::do_mount` (new, bind, recursive bind, move, remount, propagation
  changes), `do_umount`, `pivot_root` and `mount_setattr` change only mounts of
  the caller's namespace (`check_mnt`).
- A mount is busy while anything but the table and the caller holds it (an open
  file, a working directory, a mount on it). Dropping a namespace unmounts its
  tree; what still holds a mount keeps it, detached. Removing a name that another
  namespace has a mount on unmounts that mount; in the caller's own namespace it
  is `EBUSY`.
- A file open for writing holds write access on its mount (`mnt_writers`), so
  neither the mount nor its filesystem becomes read-only meanwhile.
- **Detached trees.** `Vfs::open_tree` and `Vfs::create_mount` make a tree in an
  anonymous namespace held by an `O_PATH` file at its root, whose last close
  unmounts what is left (`dissolve_on_fput`). `Vfs::move_mount` attaches it,
  including `MOVE_MOUNT_BENEATH`.
- **Propagation** follows `fs/pnode.c` per peer group: shared mounts carry a group
  id, slaves the id of the group they receive from. `mountinfo` shows `shared:N`,
  `master:N` and `propagate_from:N`. Unmount propagation follows Linux 6.15 and
  later. Propagation does not reach detached trees.

### Mount syscalls and filesystem types

`wlk/crates/kernel/src/fs/mount.rs` decodes `mount`, `umount2`, `pivot_root`,
`mount_setattr`, `open_tree`, `move_mount`, `statmount` and `listmount`;
`wlk/crates/kernel/src/fs/fsopen.rs` implements the filesystem contexts of
`fsopen`, `fsconfig`, `fsmount` and `fspick`. The kernel resolves paths and checks
`CAP_SYS_ADMIN` where Linux does.

New mounts are instances of registered filesystem types (`Kernel::register_filesystem`,
listed in `/proc/filesystems`). The kernel registers `proc`, `sysfs`, `mqueue`,
`securityfs`, `cgroup2`, `fusectl`, `fuse` and `binfmt_misc`. The facade adds
`tmpfs` (a memory filesystem in host shared memory with shmem's `size=`,
`nr_blocks=`, `nr_inodes=`, `mode=`, `uid=` and `gid=`, which a remount changes)
and `devtmpfs` (the instance at `/dev`). Mounting a filesystem that is mounted
already reuses its superblock (`sget`). `mountinfo`, `/proc/<pid>/mounts` and
`statmount` show each filesystem's own options through `Filesystem::show_options`.

### Inodes

A VFS `Inode` (`wlk/crates/vfs/src/inode.rs`) wraps the driver's node and is
interned per (superblock, inode number) while anything holds it, so hard links
and repeated lookups share one. It carries what Linux keeps on `struct inode`: the
directory lock, the removed-directory flag (`S_DEAD`), the `O_TMPFILE` linkable
flag (`I_LINKABLE`), a directory's single dentry, a tmpfs file's seals, the count
of writable shared mappings (`i_mmap_writable`), and the kernel object bound to
the inode (a FIFO's pipe, a bound Unix socket).

Why the VFS interns inodes instead of trusting drivers: per-inode state needs one
place, and VFS checks must still hold when the driver applies the change. Seals
in particular live on the VFS inode because every write, size change, allocation
and mode change passes through the VFS, so one check there covers every driver.

### Dentries

The VFS keeps the tree of names it has seen (`wlk/crates/vfs/src/dentry.rs`), for
`..`, `getcwd`, mountpoints and the rename ancestry check. Only dentries something
holds stay alive; parents hold children weakly.

- A lookup asks the driver and reuses the cached dentry only when it names the
  same object, so a name that changed behind the VFS (on a host directory) is
  never answered from a stale cache.
- A filesystem whose names change only through the VFS (`FsInfo::stable`: memory,
  package, and overlays of them) answers a cached name without asking the driver,
  as Linux's dcache does for filesystems without `d_revalidate`.
- A directory has at most one dentry. Found under a new name, its dentry moves
  there (`d_splice_alias`), so the working directory and the rename check follow
  moves made on the host.
- There is no LRU of unused dentries and no negative or attribute cache.

### Locking

Each inode has an async directory lock (`i_rwsem`, always exclusive). A walk holds
it for one lookup and its cache update. `create`, `link`, `unlink`, `rmdir`,
`rename` and `O_CREAT` hold the parent from the final lookup through the driver
call and the cache update, so their checks stay true and `O_CREAT|O_EXCL` is
atomic whatever the driver does. `rmdir` and a rename over a directory also lock
the victim and mark it removed. Cross-directory renames take the superblock's
rename lock, then both parents, ancestor first (`lock_rename`). Order is always
parent before child.

`getcwd` and `d_path` read the name tree without a rename seqlock, so a path built
during a concurrent cross-directory rename can mix old and new names.

A VFS call is only dropped mid-way when its task is torn down; blocking points use
the `Interrupt` hook instead. A call dropped after its driver call but before its
cache update leaves a stale name until the next lookup corrects it.

### Path walk

The walk (`wlk/crates/vfs/src/namei.rs`) has `link_path_walk` semantics: search
permission on every directory, symlinks followed in the middle and at the end
unless `NOFOLLOW`, at most 40 per walk (`ELOOP`), trailing slashes demand a
directory, `..` stops at the process root and climbs from a mount root to its
mountpoint. The `openat2` scopes `RESOLVE_BENEATH`, `IN_ROOT`, `NO_XDEV`,
`NO_SYMLINKS` and `NO_MAGICLINKS` are supported (`RESOLVE_CACHED` resolves
normally). A scoped walk fails a `..` with `EAGAIN` if any rename or mount changed
the tree since it started.

**Magic links.** Following a symlink asks the node's `get_link`, which defaults to
`readlink`. A pseudo filesystem may answer per caller (`/proc/self`) or with
`Link::Jump(path)`, an object rather than a string, as Linux's `nd_jump_link`: so
`/proc/self/fd/3` opens what descriptor 3 has open (an unlinked file, an `O_PATH`
file, a pipe). A walk ending on a jump has no last name (`LAST_BIND`): `O_CREAT`
opens the object, `mkdir` is `EEXIST`. Jumps are `ELOOP` under
`RESOLVE_NO_MAGICLINKS` and `EXDEV` in scoped walks.

**Objects without a name.** `Vfs::kern_mount` mounts a filesystem outside the tree,
and `Mount::pseudo_path` names one of its objects without a directory. `d_path`
shows such a path as the filesystem's `dname` says: `pipe:[ino]`, `socket:[ino]`,
`anon_inode:[eventfd]`, or `/<name> (deleted)`. The shmem filesystem for
`memfd_create` is such a mount, a tmpfs the embedder supplies with
`Kernel::with_shm`; the kernel cannot depend on a driver, so it takes one.

## Kernel filesystems

The kernel implements the filesystems that expose its own state:

- **pipefs, sockfs and anon_inodefs** (`wlk/crates/kernel/src/pseudo.rs`), mounted
  nowhere. Every pipe and socket gets an inode of its own, so `fstat` reports a
  real inode number and `/proc/<pid>/fd` names it. Event, timer, epoll, inotify
  and pid descriptors share one anonymous inode, named per class. The host's
  stdio streams look like pipes: each has a pipefs inode, so `/dev/stdout` reaches
  the same stream.
- **Character devices** (`wlk/crates/kernel/src/chrdev.rs`): `null`, `zero`,
  `full`, `random`, `urandom`, `kmsg`, `tty`, the console `hvc0`, `fuse` (10:229)
  and the others the table lists. Device nodes live on an ordinary filesystem, as
  devtmpfs is a tmpfs; `Kernel::create_device_nodes` makes them, and the kernel
  finds the driver by device number at open. An embedder's own root or a guest's
  `mknod` gets the same devices.
- **procfs** (`wlk/crates/kernel/src/procfs`). Nothing is stored: each node is
  computed from the process tree, the task table and the VFS when looked up, a
  directory is listed afresh on every read, and a file's text is produced at open
  and read from that snapshot (as `seq_file`'s first read). It covers the system
  files programs commonly read (`mounts`, `meminfo`, `cpuinfo`, `stat`,
  `filesystems`, ...), the per-process and per-thread directories (`fd`, `fdinfo`,
  `ns`, `maps`, `status`, `mountinfo`, `net/*`, the id maps, ...) and the sysctls
  under `/proc/sys`. Tunables for features the machine does not have keep their
  values without acting; `wlk/crates/kernel/src/procfs` has the full list.
  procfs holds the kernel's state weakly, so a mounted `/proc` does not keep
  the kernel alive.
- **sysfs** (`wlk/crates/kernel/src/sysfs.rs`), **securityfs** (the LSM list,
  `wlk/crates/kernel/src/lsm.rs`), **devpts** (`wlk/crates/kernel/src/tty/devpts.rs`),
  **mqueue** (`wlk/crates/kernel/src/ipc/mqueuefs.rs`) and **binfmt_misc**.
- **cgroup2** (`wlk/crates/kernel/src/cgroup/fs.rs`): directories are cgroups,
  control files are computed when looked up and keep their owner and mode, so a
  subtree is delegated by `chown`.
- **The command filesystem** (`wlk/crates/kernel/src/command`): read-only inodes
  for virtual commands, host implementations of executable files that the
  embedder registers before boot. They are executable regular files that pass the
  ordinary `execve` checks; the kernel dispatches them by open-file identity and
  runs them in the task that executed them, so filesystem visibility,
  permissions, namespaces, signals and wait status behave as for any program.
  Package commands are not virtual commands: they are ordinary files (see
  [Package filesystems](#package-filesystems)).

## The machine's root

The facade lays out the default root (`wasix_runtime::default_root`,
`lib/wasix/runtime/src/lib.rs`) as a small Linux system on a memory filesystem:
`/bin`, `/usr/bin` and `/usr/lib` for packages and mounts to fill, `/root`,
`/home/user`, `/run` (with `/var/run` linking to it), and in `/etc` `passwd` and
`group` (root, the machine's user, `nobody`, and Debian's `users` and `nogroup`),
`hostname`, `hosts`, `protocols` and `resolv.conf`.
`/lib/modules/<release>/modules.builtin` names the Linux drivers whose interfaces
the kernel implements, for programs that probe for a driver.

On that root, or on an embedder's (`MachineBuilder::root`, `Machine::with_root`),
the facade mounts:

| Path | Filesystem | Flags |
| --- | --- | --- |
| `/proc` | procfs | nosuid, nodev, noexec |
| `/sys` | sysfs, with securityfs at `/sys/kernel/security` and cgroup2 at `/sys/fs/cgroup` | nosuid, nodev, noexec |
| `/dev` | devtmpfs (a memory filesystem) with the device nodes and `fd`, `stdin`, `stdout`, `stderr` links into `/proc/self/fd` | nosuid |
| `/dev/shm` | sticky world-writable tmpfs (POSIX shared memory) | nosuid, nodev |
| `/dev/pts` | devpts | nosuid, noexec |
| `/tmp` | sticky world-writable tmpfs | nosuid, nodev |

A kernel filesystem that cannot be mounted is left out with a warning in the log.

Nothing can be mounted over `/`, so the root is itself an overlay when it needs
layers. `Machine::mount_root_layers` stacks read-only layers (package volumes, a
host directory mapped to `/`, the command layer) under the root's writable top
layer, which holds `/etc`, `/tmp` and every change. `Machine::set_root_upper` (or
`set_root_upper_host_dir`) makes a persistent filesystem that top layer. The root
can only change on a fresh machine, before anything is mounted or run (`EBUSY`).
Other mounts use `Machine::mount`, `mount_host_dir`, `mount_layer` and
`mount_package_volume`.

## Permissions

The VFS implements `generic_permission` over the owner, group (with supplementary
groups) and other bits, plus the DAC-override capabilities; sticky directories;
set-gid inheritance and the umask at creation; and the `chmod`, `chown` and
`utimensat` ownership rules. A node may decide instead (`Node::permission`, Linux's
`i_op->permission`); procfs does for `/proc/sys/net`. Read-only filesystems and
mounts give `EROFS` where Linux does. Processes run as an unprivileged user by
default (uid and gid 1, without capabilities); the embedder can choose another,
including root.

**POSIX ACLs** follow `fs/posix_acl.c` (`wlk/crates/vfs/src/posix_acl.rs`). A
driver stores them as the `system.posix_acl_access` and `system.posix_acl_default`
extended attributes; the VFS validates them, maps ids to and from the caller's
user namespace, caches them per inode, consults them in permission checks, applies
default ACLs at creation instead of the umask, and rewrites them on `chmod`. A
host directory's ACLs name host users, mapped as file owners are.

**Inode flags** follow `fs/file_attr.c` (`FS_IOC_GETFLAGS`/`SETFLAGS`,
`FS_IOC_FSGETXATTR`/`FSSETXATTR`, `file_getattr`/`file_setattr`). The VFS
enforces immutable and append-only where Linux does. The memory filesystem keeps
tmpfs's flags; a host directory passes requests to the host, which enforces its
own; an overlay copies up before a change and keeps immutable/append protections
in `overlay.protattr` xattrs so they do not block installing upper copies.

**User namespaces.** Capabilities count over an inode only if the caller's user
namespace maps its owner and group (`capable_wrt_inode_uidgid`). A filesystem
belongs to the user namespace it was mounted for, and only ids that namespace maps
can own what is made on it (`EOVERFLOW`). A user namespace's root may mount only
types marked `FS_USERNS_MOUNT` (tmpfs, mqueue, procfs, sysfs, cgroup2,
binfmt_misc, fuse) in a mount namespace
it owns; mounts copied into a less privileged mount namespace are locked
(`MNT_LOCKED`). Set-user-ID bits apply only on filesystems of the caller's user
namespace or an ancestor.

**Security modules.** Path operations call the hooks of `vfs::Security`
(`wlk/crates/vfs/src/security.rs`, Linux's `security_file_open` and
`security_path_*`) after the mode-bit checks. The kernel's Landlock
(`wlk/crates/kernel/src/landlock.rs`) implements them.

## Locks and leases

`LockManager` (`wlk/crates/vfs/src/locks.rs`) holds `flock` locks (owned by an
open file), POSIX record locks (owned by a process, dropped when it closes any
descriptor of the file) and OFD record locks (owned by an open file). Record
locks of both kinds conflict with each other and split and merge as Linux's;
`flock` locks are separate. Blocking requests wait for any lock change, and
`F_SETLKW` detects deadlock cycles between processes (`EDEADLK`). A signal ends
the wait, and the call restarts unless the handler lacks `SA_RESTART`.

Leases follow `fs/locks.c` (`generic_setlease`, `__break_lease`). The inode
counts writers and read-only opens as Linux does (`i_writecount`, `i_readcount`),
so lease conflicts match. An open or truncation that conflicts with a lease
notifies the holder (`SIGIO` or the `F_SETSIG` signal) and waits until the holder
gives way or `fs.lease-break-time` passes; `O_NONBLOCK` fails with `EWOULDBLOCK`
instead. The kernel hands the VFS the clock, the break time and the interruptible
sleep (`LeaseWait`). The embedder's own opens break no leases.

## Change notification

Every change the VFS makes is reported to one `FsWatcher`
(`wlk/crates/vfs/src/notify.rs`) as an `FsEvent` keyed by object identity
(superblock id, inode number). The kernel implements it to feed all of Linux's
notification interfaces:

- **inotify** (`wlk/crates/kernel/src/fs/inotify.rs`).
- **dnotify** (`wlk/crates/kernel/src/fs/dnotify.rs`), `F_NOTIFY` with
  `DN_MULTISHOT`, signalling with `SIGIO` or the `F_SETSIG` signal.
- **fanotify** (`wlk/crates/kernel/src/fs/fanotify.rs`): notification, content and
  pre-content classes; marks on inodes, mounts, filesystems and mount namespaces;
  descriptor or file-identifier reporting; and permission events, which the VFS
  waits on before an open and the kernel before a read. Pre-content events
  (`FAN_PRE_ACCESS`) apply only on filesystems that opt into HSM: host ext4, XFS
  and btrfs do, tmpfs does not.
- **Notification pipes** (`pipe2(O_NOTIFICATION_PIPE)`,
  `wlk/crates/kernel/src/watch_queue.rs`), which key watches
  (`KEYCTL_WATCH_KEY`) post to.

While nothing watches, the VFS does not build data-access events at all. Changes
made on the host side of a host directory are not seen. Events name the task
that caused them; deep in the VFS that is the task whose syscall this thread is
running (`wlk_syscalls::current_task`, set for each call by the syscall
entry).

## Drivers

### Memory filesystem

`wlk-vfs-mem` (`wlk/crates/vfs-mem`) is tmpfs, after `mm/shmem.c` and
`fs/libfs.c`. File data is stored sparsely in fixed-size blocks and allocation is
tracked as ranges, so `fallocate` and hole punching cost what they touch.
Directory cookies are insertion offsets that are never reused, as tmpfs's
`simple_offset` map.

- **Limits.** `size=` and `nr_inodes=` (`Limits`) default to half of the machine's
  memory (4 GiB when the embedder does not say) and an inode per two pages, as
  tmpfs's defaults; past them, writes and creation fail with `ENOSPC`. A memory
  filesystem can also charge a machine-wide memory budget
  (`MemFs::try_with_memory_budget`).
- **Quotas.** `quota`, `usrquota` and `grpquota` with hard limits, soft-limit
  grace periods and `quotactl_fd` follow `mm/shmem_quota.c` and
  `fs/quota/dquot.c`; exhaustion is `EDQUOT`. Quotas cannot be enabled on remount
  or outside the initial user namespace.
- **Shared pages.** A memory filesystem given host shared memory
  (`MemFs::with_shared_pages`, a `wlk-pages` `Provider`) keeps each regular
  file's data in a host shared memory object, so the kernel can map a file's own
  pages into every process that maps it. memfd, `/dev/shm`, `/tmp` and the default
  root use this. The object's length never shrinks, so no mapping ever reaches
  past it (no host `SIGBUS`); truncation still frees memory by punching holes.
  Writable shared mappings map the object; read-only ones stay copies, so a guest
  cannot write a file it may only read.
- **Charging shared mappings.** Host faults cannot call the kernel, so shared
  file mappings, and their growth by `mremap`, charge the exposed range eagerly
  in 4 KiB blocks, holes and ranges past EOF included. Exhaustion fails `mmap` or
  `mremap` with `ENOMEM` at once, where Linux would deliver `SIGBUS` at fault time.
  A mapping keeps its reservation across hole punching and truncation.

### Host directories

`wlk-vfs-host` (`wlk/crates/vfs-host`) maps a host directory into the guest
tree. The guest must never reach anything outside it: the VFS resolves every path
itself, symlinks and `..` included, and the driver only resolves single names in
a directory it already holds.

- **Linux** (`src/linux.rs`). Every object is held as an `O_PATH` descriptor and
  every name is resolved with `openat(dir, name, O_PATH | O_NOFOLLOW)`: one
  component, never `..`, never following a symlink. No host path string exists
  that a rename on the host could redirect, and a file removed on the host stays
  usable through a guest that holds it. Operations an `O_PATH` descriptor cannot
  do go through `/proc/self/fd/N`, as libfuse's `passthrough_ll` does, so the
  driver requires `/proc`. An open file's handle keeps the descriptor its open
  returned, and a file the guest creates keeps its creating descriptor, so a file
  created read-only stays writable through the open that made it, as on Linux.
- **macOS 13 and later** (`src/macos.rs`). Objects are pinned by vnode
  descriptors (`O_EVTONLY | O_SYMLINK`) and searchable directories by `O_SEARCH`
  grants. A name whose metadata is readable but which cannot be pinned (a mode-000
  file) is returned as a [name observation](#name-observations). Data opens walk
  beneath the pinned root without following symlinks and verify device and inode
  identity before any I/O; reopening an unlinked or no-longer-contained node can
  fail with `ESTALE`. `freadlink` is resolved at run time, so the binary still
  loads on older macOS, where `open` returns `Unsupported`. Native export handles,
  unnamed files and hard links are not available. Symlink reads keep the host's
  errors: APFS can discard an unlinked symlink's body while it is still open.
- **Other hosts** return `Unsupported`.
- **Ownership.** Objects owned by the host user running the machine appear as
  owned by the configured guest user (`Options::owner`, uid and gid 1 by default),
  and the reverse when the guest changes ownership; other ids pass through.
- **Inode numbers** are the host's, except on host mounts inside the directory,
  whose device index is folded into the high bits (as overlayfs's `xino`), and
  numbers too large to fold, which come from a counter.
- **Threads.** Host calls run on the calling thread, as a native process's do: a
  guest thread has an OS thread of its own. `Options::offload` sends them to the
  host's blocking pool instead, for an embedder thread that must stay responsive.

### Package filesystems

`wlk-vfs-package` (`wlk/crates/vfs-package`) mounts a package volume
read-only, like squashfs or erofs.

- **Sources.** `PackageFs::new` and `with_owner` read one volume of a webc v3
  package with the v3 reader: a directory's entries are parsed on first lookup or
  read into a name-ordered table that lookups binary-search, and file data is a
  slice of the container's buffer (an mmap or `Bytes`), copied only into the
  caller's buffer. `PackageFs::from_volume` reads a version-independent
  `webc::Volume` lazily (resolved packages backed by webc v2 use it).
  `PackageFs::from_files` and `from_shared_files` build the same tree from paths
  and buffers. `wasix_runtime::Package::from_bytes` migrates webc v2 to v3 in memory.
- **Untrusted images.** Mounting a v3 volume decodes every directory once and
  refuses (`PackageFsError::Malformed`) entries that do not decode or point outside
  the volume, invalid names (empty, `.`, `..`, with `/` or NUL, too long,
  duplicated) and shared or looping directories. A `from_volume` volume is checked
  where it is read, and a malformed part is an I/O error for whoever reaches it.
  webc 12 panics on some malformed entries; the driver contains that where panics
  unwind, but `panic = "abort"` builds rely on webc's own checks.
- **Metadata.** Objects are owned by root unless the embedder picks an owner
  (the facade's `Machine::package_layer` makes the machine's user the owner, so
  the guest can change copied-up files);
  files and directories are `0755` (files are executable because v3 records no
  mode bits and packages carry programs), symlinks `0777`. Modification times
  come from the image, with one second for a missing or epoch time; trees built
  from buffers report the epoch. The one-second fallback matters: caches that
  validate by timestamp, such as PHP's OPcache, treat a zero mtime as stale and
  recompile on every request. Inode numbers come from a per-volume counter
  (root 1), assigned when a directory is first parsed, so no two objects share
  one.
- **Read-only.** `FsInfo::read_only` makes the VFS answer `EROFS` and `statfs`
  report `ST_RDONLY`; `f_type` is `0x77656263` ("webc"). There are no extended
  attributes and no holes.

How packages appear in a machine:

- `Machine::package_layer` makes a volume into a `Layer` once, checking every
  directory; `Machine::mount_layer` mounts clones of it, read-only or copy-on-write
  as the lower layer of an overlay with an in-memory upper.
- `wasmer run` mounts the `fs` volumes of the whole dependency tree copy-on-write,
  the root package's over its dependencies'. A volume at `/` (and a host directory
  mapped to `/`) becomes a read-only lower layer of the root instead.
- **Commands.** Package commands are ordinary executable files at `/bin/<name>`
  and `/usr/bin/<name>` of a read-only layer under the root
  (`Machine::commands_layer`), and `wasmer run` starts the entry by `execve`ing
  `/bin/<name>`. Scripts, `PATH` lookup and `/proc/self/exe` then work without the
  kernel knowing about packages. The first command of each name wins. Until a
  copy-up replaces it, a command file shares the atom's `Arc<OwnedBuffer>`, so an
  embedder can recognise the opened command by pointer identity.
- **`--use` packages.** For packages injected with `wasmer run --use`, the
  program's own layout has priority at a shared mount path, and among injected
  packages earlier flags win. The same order resolves duplicate command names.
- **Live imports.** When guest `wasmer run` is enabled
  (`lib/wasix/runtime/src/package/import.rs`), the facade keeps appenders for the root
  and package-volume overlays, and each package resolved at run time adds one
  bottom layer to each affected overlay. Existing entries, whiteouts and earlier
  imports keep precedence; mappings blocked by an existing non-directory or a
  non-appendable mount are reported as hidden. The importer deduplicates by
  resolved identity and allows 128 distinct packages per machine by default.

### Overlay filesystem

`wlk-vfs-overlay` (`wlk/crates/vfs-overlay`) follows Linux overlayfs.
`OverlayFs::new(upper, lowers)` stacks an optional writable upper layer over up
to 254 read-only lower layers (`MAX_LOWERS`), topmost first. Every layer can be
any driver. Without an upper layer, the overlay is read-only.

- **Lookup.** A name resolves top-down. A non-directory hides everything below it,
  directories with the same name merge until one is opaque, and a whiteout hides
  the name in all lower layers.
- **On-disk format** matches Linux's, so a host upper directory stays compatible
  with the kernel's overlayfs. A whiteout is a 0/0 character device, or, where the
  upper driver cannot make one (a host directory without `CAP_MKNOD`), an empty
  file with an `overlay.whiteout` xattr in a directory marked `overlay.opaque=x`
  (Linux 6.7's xwhiteouts). An opaque directory has `overlay.opaque=y`. Markers
  are written as `trusted.overlay.*`, falling back to `user.overlay.*`; both are
  read and both are hidden from programs.
- **Copy-up** runs before anything changes a lower object: open for write,
  `setattr`, xattr changes, `link`, and any entry change in a lower directory.
  Ancestors are copied first. Data is copied with holes preserved, with mode,
  ownership, xattrs, atime and mtime. A copy is created `0600` (directories
  `0700`) and gets its real mode last, so it can be filled whatever its final
  mode bits. There is no workdir: a regular file is filled
  while unnamed (`O_TMPFILE`) and linked in when complete, where the upper driver
  supports that, and a replacing whiteout is made under a temporary name and
  renamed over the entry, so a failure changes nothing. A file opened read-only
  before its copy-up switches to the copy on its next access (Linux 4.19 and
  later).
- **Removal** leaves a whiteout wherever a lower layer still has the name.
  Creating a directory over a whiteout makes it opaque.
- **Rename** of a directory with lower parts is `EXDEV`, as Linux without
  `redirect_dir`; programs fall back to copying. `RENAME_WHITEOUT` is `EINVAL`.
- **Inode numbers** follow `xino`: a real number below 2^56 combined with its
  layer index in the top byte, a counter otherwise. A copied-up object keeps its
  lower origin's number (remembered in memory, not in an xattr). Hard links
  between lower files are separate objects, broken by copy-up as Linux with
  `index=off`, and each takes a counter number while in use, because a number is
  an identity in the VFS.
- **readdir** snapshots the merged listing when reading starts at cookie 0, as
  `ovl_dir_cache`. A merged directory reports `nlink` 1; `statfs` comes from the
  upper layer, or the top lower layer without one.
- **Locking.** One overlay-wide lock serialises namespace changes and metadata
  copy-ups; data copy-up for an open-for-write happens outside it, with a
  per-object lock so only one copy is made.
- **Live append.** `OverlayFs::new_appendable` returns an `OverlayAppender` that
  adds a lowest layer to a mounted overlay. Existing inodes, open files, working
  directories and mounts stay in place; a cached directory picks up new lower
  directories on its next operation, and an open directory stream keeps its
  listing until rewind. Appends honour existing whiteouts and opaque directories,
  while a name removed from the upper layer only (never present below) becomes
  available to a later append.

`PrefixFs` (`src/prefix.rs`) presents a filesystem below a chain of synthetic
read-only directories, for layers that must appear at a subpath.

### Browser filesystems

`wlk-vfs-web` (`wlk/crates/vfs-web`) adapts the driver traits to a
request/reply protocol, so a JavaScript provider, or a `LocalProvider` over an
existing memory, overlay or package driver, can back a guest filesystem. The VFS
still makes every path and permission decision. The provider contract (byte
names, exact 64-bit values, resource leases, atomic append and rename, bounded
I/O and directory batches) is in the [crate README](../../wlk/crates/vfs-web/README.md);
how browsers embed it is in [browser.md](browser.md).

### FUSE

`fuse` and `fuse.NAME` mount a userspace server through `/dev/fuse`
(`wlk/crates/kernel/src/fuse`). The protocol is negotiated at INIT, from 7.23
through 7.46; wire records stay private to the kernel and only the device ioctls
are guest ABI. `fuseblk` returns `ENODEV`.

- **Mounting.** Options include `fd=`, `rootmode=`, `user_id=`, `group_id=`,
  `allow_other`, `default_permissions`, `max_read=` and `subtype=`. The device
  must have been opened in the mounting user namespace. A namespace root may
  mount, and a `fusermount3` helper can do the mount inside the machine. Without
  `allow_other`, all of the caller's uids and gids must match the mount owner.
- **Caching.** Entry and attribute timeouts control revalidation. Positive cached
  entries hold weak inode references; active dentries, files and requests hold
  lookup counts. Invalidation, deletion and poll notifications from the server
  update those caches and wake poll, epoll and AIO waiters.
- **I/O.** Reads and writes go to the server without a page cache. INIT offers no
  writeback caching, splice, passthrough or DAX. Private `mmap` uses the kernel's
  copied mapping model. Shared `mmap` is `ENODEV`, because copied shared pages
  cannot stay coherent with server invalidations.
- **Teardown.** Normal close and exit wait for FLUSH; a fatal teardown queues an
  interrupted FLUSH and a background RELEASE, and RELEASE keeps the inode alive
  until its reply so FORGET cannot overtake it. The last unmount waits for
  DESTROY; a lazy unmount sends it at the final reference. `fusectl` at
  `/sys/fs/fuse/connections` exposes each connection's `waiting` and `abort`
  files. `max_background` and `congestion_threshold` are honoured.

The kernel's unit tests drive the protocol through the device without a host
FUSE dependency.

## Other users of the VFS

The native SDK's in-memory `Directory` storage is a `MemFs` behind a private
`Vfs` that it never exposes; see [sdk-and-cli.md](sdk-and-cli.md).

## Current limitations

- Host directories work on Linux and macOS 13+ only. On Windows they are not
  implemented, so CLI host-directory mounts (`wasmer run --volume`) fail there.
- Changes made on the host side of a host directory raise no inotify, dnotify or
  fanotify events.
- The VFS has no LRU of unused dentries and no negative or attribute cache.
- `FAN_FS_ERROR` marks are accepted, but no driver reports filesystem errors, so
  none are generated.
- FUSE has no page cache, no shared `mmap`, and no writeback, splice, passthrough
  or DAX.
- Shared memory-filesystem mappings are charged eagerly at `mmap` time and fail
  with `ENOMEM`, where Linux charges at fault time and delivers `SIGBUS`.
- Overlay directory renames with lower parts return `EXDEV` (no `redirect_dir`),
  and lower hard links are broken by copy-up (no `index`).
