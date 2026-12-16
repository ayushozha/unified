# Crate Index: `wlk-vfs` (`vendor/wasmer-next/wlk/crates/vfs`)

- **Source tree:** `wasmer-next` · **Files:** `22` · **Lines:** `11692` · **Functions:** `681` (`344` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/bootstrap.rs` | 281 | 16 (1) | `panics` | Trusted startup of a private namespace from already owned directory capabilities. |
| `src/cred.rs` | 535 | 40 (18) | — | Credentials and the mode-bit permission checks of Linux's `fs/namei.c`. |
| `src/dentry.rs` | 342 | 31 (26) | `locks` | Names: the tree of directory entries the VFS has seen (Linux's dcache). |
| `src/driver.rs` | 634 | 83 (0) | `mmap-cow` | The interface filesystem drivers implement. |
| `src/export.rs` | 140 | 5 (3) | — | File handles: the VFS half of Linux's `fs/fhandle.c` and `fs/exportfs/expfs.c`. |
| `src/file.rs` | 586 | 51 (44) | `mmap-cow` | Open files: the filesystem part of an open file description. |
| `src/fileattr.rs` | 207 | 6 (5) | — | Miscellaneous inode attributes (`FS_IOC_GETFLAGS`, `FS_IOC_FSGETXATTR`, `file_getattr`): |
| `src/inode.rs` | 527 | 44 (27) | `locks`, `panics` | The VFS's own inode (Linux's in-core `struct inode` and the inode cache). |
| `src/lib.rs` | 516 | 29 (24) | `locks` | The single VFS: mount trees, path walking, the name cache, permission checks, file locks, |
| `src/locks.rs` | 849 | 48 (12) | `locks`, `panics` | Advisory file locks (Linux's `fs/locks.c`): `flock` locks, which belong to an open file; |
| `src/mount.rs` | 761 | 62 (52) | `locks`, `panics` | Filesystem instances, mounts, mount namespaces and the mount table (Linux's `fs/mount.h` |
| `src/namei.rs` | 755 | 34 (20) | `panics` | Path walking, after Linux's `fs/namei.c` (`link_path_walk`, `walk_component`, `pick_link`, |
| `src/namespace.rs` | 990 | 42 (26) | `panics` | Changing mount trees: `mount(2)`'s operations, `umount2`, `pivot_root`, `mount_setattr` |
| `src/notify.rs` | 158 | 10 (0) | — | Change notification hooks (Linux's `fsnotify`). |
| `src/ops.rs` | 2222 | 63 (34) | `panics` | Path operations with Linux's checks and error precedence (`fs/namei.c`, `fs/open.c`, |
| `src/pnode.rs` | 850 | 43 (17) | `panics` | Mount propagation (Linux's `fs/pnode.c`) and the tree copies it is made of (`clone_mnt`, |
| `src/posix_acl.rs` | 643 | 25 (16) | `panics` | POSIX ACLs (`fs/posix_acl.c`): the `system.posix_acl_access` and |
| `src/quota.rs` | 20 | 7 (0) | — | Filesystem quota operations (`struct quotactl_ops`, fs/quota/quota.c). |
| `src/seals.rs` | 189 | 11 (10) | `mmap-cow` | File seals (`F_ADD_SEALS`), after Linux's `mm/memfd.c` and the checks in `mm/shmem.c`. |
| `src/security.rs` | 66 | 8 (0) | — | The hooks a Linux security module has in path operations (`include/linux/security.h`): |
| `src/sync.rs` | 38 | 8 (0) | `locks` | Locks that a host panic does not wedge, as the kernel's: a panic in one syscall poisons the |
| `src/types.rs` | 383 | 15 (9) | — | Plain data shared by the VFS and its drivers. |
