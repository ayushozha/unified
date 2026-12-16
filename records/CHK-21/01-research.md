# CHK-21, CHK-06, SEC-18 & CHK-25 Gate 1 Research — File-Backed SQLite WAL CoW VFS, POSIX Open-FD Restoration, Resource Quotas & Time-Travel State Diff Inspector

## 1. Upstream Files & WASI/WASIX Syscall Surface Inspected

1. **`benchmarks/omniworld/engine/src/py_vm.rs` & `benchmarks/omniworld/omniworld_core.py`:**
   - `omniworld_core.py:34` previously opened only `:memory:` SQLite (`sqlite3.connect(":memory:")`), never exercising file-backed SQLite or `PRAGMA journal_mode=WAL`.
   - Inspecting the import table of unmodified `fixtures/python313_unmodified.wasm` (`18,086,812` bytes, `sha256=3fc48792...`) against `py_vm.rs:811–2074` uncovered why real file-backed SQLite (`sqlite3.connect("/world/corp.db")`) and WAL mode previously failed or risked corruption:
     - **`wasi_snapshot_preview1::fd_pread(i32, i32, i32, i64, i32) -> i32`** and **`fd_pwrite(i32, i32, i32, i64, i32) -> i32`**: SQLite's `os_unix.c` (`unixRead` / `unixWrite`) compiles with `USE_PREAD = 1` on WASI, performing all `.db`, `.db-wal`, and `.db-shm` page reads/writes via positional `pread`/`pwrite` (which must NOT mutate the open file description's sequential `offset`). Both were falling through to `py_vm.rs:2059`'s generic `WASI_ENOSYS` (`52`) stub!
     - **`wasi_snapshot_preview1::fd_filestat_set_size(i32, i64) -> i32` (`ftruncate`)** and **`fd_allocate(i32, i64, i64) -> i32`**: Required by SQLite to size the `32 KiB` `.db-shm` WAL-index region and to truncate `.db-wal` / rollback journals on `PRAGMA wal_checkpoint(TRUNCATE)` and `PRAGMA journal_mode=TRUNCATE`. Both were stubbed to `WASI_ENOSYS`!
     - **`wasi_snapshot_preview1::path_rename(i32, i32, i32, i32, i32, i32) -> i32`** and **`path_remove_directory(i32, i32, i32) -> i32`**: Required for atomic file replacement, `VACUUM`, and directory cleanup; previously stubbed to `WASI_ENOSYS`.
     - **`path_unlink_file` while an FD remains open (`py_vm.rs:1308`):** Previously inserted `OverlayEntry::Deleted` keyed solely by path string while `OpenFd` also referenced the file by path string! Unlinking an open file (standard POSIX pattern used by SQLite anonymous temp B-trees/statement journals and Python `tempfile.TemporaryFile`) immediately broke subsequent `fd_read`/`fd_write`/`fd_filestat_get` on the still-open FD with `WASI_ENOENT` (`44`).
     - **`wasix_32v1::fd_dup(i32, i32) -> i32`**, **`wasix_32v1::fd_dup2(i32, i32, i32, i32) -> i32` (`fcntl(F_DUPFD)`)**, and **`wasi_snapshot_preview1::fd_renumber(i32, i32) -> i32`**: Previously stubbed to `WASI_ENOSYS`, and `py_vm.rs` used a flat 1-level `BTreeMap<i32, OpenFd>` that could not model two descriptors sharing one underlying POSIX open-file-description offset.
2. **`vendor/wasmer-next/lib/wasix/v1-adapter/src/abi/{errno.rs,fs.rs}` & `src/calls/{fs.rs,path.rs}`:**
   - Verified exact WASI preview1 alphabetical errno numbers (critically: `WASI_EACCES = 2`, `WASI_EBADF = 8`, `WASI_EEXIST = 20`, `WASI_EFBIG = 22`, `WASI_EINVAL = 28`, `WASI_EIO = 29`, `WASI_EISDIR = 31`, **`WASI_EMFILE = 33`** [not Linux's `24`!], `WASI_ENOENT = 44`, **`WASI_ENOSPC = 51`**, `WASI_ENOSYS = 52`, `WASI_ENOTDIR = 54`, **`WASI_ENOTEMPTY = 55`**, `WASI_EOVERFLOW = 61`, `WASI_EPERM = 63`, `WASI_ERANGE = 68`).
   - Verified `wasix_32v1::fd_dup2(fd, min_fd, cloexec, out)` allocates the lowest free FD `>= min_fd`, while `path_open` derives `O_RDONLY` / `O_WRONLY` / `O_RDWR` from `rights_base` (`Rights::FD_READ = 1 << 1`, `Rights::FD_READDIR = 1 << 14`, `Rights::FD_WRITE = 1 << 6`) and status flags from `Fdflags` (`APPEND = 1 << 0`, `DSYNC = 1 << 1`, `NONBLOCK = 1 << 2`, `RSYNC = 1 << 3`, `SYNC = 1 << 4`).
3. **`vendor/wasmer-next/wlk/crates/vfs/src/{lib.rs,quota.rs}` & `vendor/wasmer-engine/lib/engine/src/entities/{world_slot.rs,world_checkpoint.rs}`:**
   - `wlk-vfs` defines Linux-kernel-style async mount/dentry traits (`QuotaOps`), whereas `wasmer-engine`'s synchronous `WorldSlot<C>` / `WorldExecutor` (`ENG-15`) and `WorldCheckpointArchive` / `IncrementalWorldDelta` (`ENG-08`) lacked a first-class engine-level Copy-on-Write VFS overlay, two-level POSIX FD table, deterministic quota enforcer, and time-travel state diff inspector.

---

## 2. Root-Cause Analysis Across the 4 Coupled Capabilities

| Capability | Root Gap Before PR #9 | Architectural Requirement |
| --- | --- | --- |
| **`CHK-21` (`File-backed SQLite / DuckDB WAL CoW safety`)** | Host `os.fork()` shares `.db`, `.db-wal`, and `.db-shm` files on disk, causing instant WAL checksum/index corruption across branches (`EC-09`), while `py_vm.rs` lacked `fd_pread`, `fd_pwrite`, `fd_filestat_set_size`, `path_rename`, and inode-level open-file isolation. | Implement per-inode `Arc<Vec<u8>>` Copy-on-Write storage + complete positional I/O (`pread`/`pwrite`), `ftruncate`, `fallocate`, `rename`, and per-world advisory lock state so mid-transaction multi-file SQLite WAL worlds (`corp.db` + `corp.db-wal` + `corp.db-shm`) fork into `1,024+` concurrent committing/rolling-back branches with `100%` `PRAGMA integrity_check == 'ok'`. |
| **`CHK-06` (`File descriptor restoration`)** | 1-level `fd -> path` map broke `dup` shared offsets and returned `ENOENT` on `unlink`-while-open or `rename`-over-open files. | Two-level POSIX descriptor table (`Fd -> FdEntry -> OpenFileDescriptionId -> OpenFileDescription -> InodeId`) supporting `dup`/`dup_min_fd`/`renumber` shared offsets, `nlink == 0` anonymous open-inode survival across `fork_cow`/`rewind`/`.wchk` disk persistence, and deterministic lowest-free-FD allocation. |
| **`SEC-18` (`Resource exhaustion protection`)** | Unbounded `fds` and `overlay` allowed hostile guest code to open millions of descriptors or allocate gigabytes in VFS memory until host OOM. | Enforce `VfsResourceQuota { max_open_fds, max_overlay_bytes, max_single_file_bytes, max_overlay_entries }` **before** mutating or resizing buffers, returning exact WASI `EMFILE` (`33`), `ENOSPC` (`51`), and `EFBIG` (`22`), charging still-open unlinked inodes until last FD close, and crediting bytes back immediately on `unlink`, `ftruncate` shrink, `O_TRUNC`, `rename` overwrite, and `rewind`. |
| **`CHK-25` (`Time-travel state diff inspector`)** | No API existed to inspect *what* diverged between two branched `WorldSlot`s across linear memory, Wasm globals/tables, VFS files, and open FDs. | Provide `diff_world_slots` -> `WorldStateDiff` (with `.to_json_pretty()`) reporting changed/zeroed `4 KiB` memory chunks, per-instance mutable global deltas, function-table slot diffs, VFS file creations/modifications (sizes + `BLAKE3` digests, fast-pathed via `Arc::ptr_eq`)/deletions, and open FD offset/flag/target changes in microseconds. |

---

## 3. Exact Design Chosen (`vendor/wasmer-engine/lib/engine/src/entities/cow_vfs.rs`)

### 3.1 `VfsBaseLayer` & Inode-Backed `CowOverlayVfs` (`CHK-06` & `CHK-21`)
- **`VfsBaseLayer` (`Send + Sync`):** Immutable shared base directory tree (`files: BTreeMap<String, Arc<Vec<u8>>>`, `dirs: BTreeSet<String>`) loaded once and shared via `Arc<VfsBaseLayer>` across all worlds (`0` bytes charged against per-world `overlay_bytes_used`).
- **`CowOverlayVfs` (`Clone + Send + Sync`):**
  - **Namespace Layer (`entries: BTreeMap<String, VfsNamespaceEntry>`):** Maps normalized absolute virtual paths to `File(InodeId)`, `Dir { ino: u64, mtime_ns: u64 }`, `Symlink { ino: u64, target: String, mtime_ns: u64 }`, or `Tombstone` (whiteout hiding an underlying `VfsBaseLayer` path).
  - **Inode Table (`inodes: BTreeMap<u64, VfsFileInode>`):** Each regular-file inode holds `(ino: u64, data: Arc<Vec<u8>>, nlink: u32, open_refcount: u32, dirty_overlay: bool, mtime_ns: u64)`.
    - Cloning `CowOverlayVfs` at `WorldSlot::fork_cow` time clones `Arc<Vec<u8>>` pointers in `O(inodes)` (`0` file payload bytes copied); subsequent writes detach only the written inode via `Arc::make_mut(&mut inode.data)`.
    - Read-only opens of base files wrap `Arc::clone(&base_bytes)` with `dirty_overlay = false` (`0` overlay quota used). The first write/truncate promotes `dirty_overlay = true` and accounts the full buffer against `overlay_bytes_used`.
    - `unlink` or `rename`-overwrite decrements `nlink`. If `nlink == 0 && open_refcount > 0`, the inode survives as an anonymous unlinked inode (reachable via existing FDs across `read`/`pread`/`write`/`pwrite`/`seek`/`ftruncate`/`fstat`/`fork_cow`/`rewind`/`.wchk` disk serialization!) until `open_refcount` hits `0` on `fd_close`, when it is reclaimed and its bytes credited back to `overlay_bytes_used`.
  - **Two-Level POSIX FD Table (`fds: BTreeMap<i32, VfsFdEntry>` -> `open_files: BTreeMap<u64, VfsOpenFileDescription>`):**
    - Pre-populates FDs `0` (`Stdin`), `1` (`Stdout`), `2` (`Stderr`), and `3` (`PreopenDir("/")`).
    - Supports `path_open`, `fd_read`, `fd_pread`, `fd_write`, `fd_pwrite`, `fd_seek`, `fd_tell`, `fd_filestat_get`, `fd_filestat_set_size` (`ftruncate`), `fd_allocate`, `fd_fdstat_get`, `fd_fdstat_set_flags`, `fd_dup`, `fd_dup_min` (`F_DUPFD`), `fd_renumber`, `fd_close`, `fd_readdir`, `fd_advisory_lock`, `path_create_directory`, `path_remove_directory`, `path_unlink_file`, `path_rename`, `path_link`, `path_symlink`, and `path_readlink`.
  - **Binary Checkpoint Codec (`encode(&self) -> Result<Vec<u8>, String>`, `decode(base: Arc<VfsBaseLayer>, bytes: &[u8]) -> Result<Self, String>`):**
    - Self-identifying `COWVFS01` binary format preserving quota settings, `overlay_bytes_used`, namespace entries (including tombstones & symlinks), all live inodes (including `nlink == 0` anonymous open inodes!), and the full two-level `fds -> open_files` graph (preserving `dup` shared-offset aliasing across `.wchk` and `.wdlt` checkpoints!).

### 3.2 Deterministic Quota Enforcement (`SEC-18` — `VfsResourceQuota`)
- Checked atomically prior to mutation:
  - `fds.len() >= quota.max_open_fds` on `path_open` / `fd_dup` / `fd_dup_min` -> `WASI_EMFILE` (`33`).
  - `new_file_len > quota.max_single_file_bytes` on `write` / `pwrite` / `ftruncate` / `fallocate` -> `WASI_EFBIG` (`22`).
  - `overlay_bytes_used + delta > quota.max_overlay_bytes` or `active_overlay_entries > quota.max_overlay_entries` -> `WASI_ENOSPC` (`51`).

### 3.3 Time-Travel State Diff Inspector (`CHK-25` — `WorldStateDiff` & `diff_world_slots`)
- Compares any two `WorldSlot<C>` snapshots (`slot_a`, `slot_b`) and optional `(&CowOverlayVfs, &CowOverlayVfs)`:
  - Scans `4 KiB` memory chunks (`64`-bit word comparison), per-instance `MutableGlobalsSnapshot` entries, `FunctionTableSnapshot` slots, effective VFS file/directory trees (using `Arc::ptr_eq` to skip unchanged files in `O(1)` and computing `BLAKE3` digests only on created/modified files), anonymous unlinked inode counts, and open FD offset/flag/target changes, serializing cleanly to JSON via `WorldStateDiff::to_json_pretty()`.
