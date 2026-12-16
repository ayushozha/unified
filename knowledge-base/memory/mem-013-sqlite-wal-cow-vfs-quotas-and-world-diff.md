# Memory Card 013 — File-Backed SQLite WAL CoW VFS, Two-Level POSIX Open-FD Persistence, Resource Quotas & `WorldStateDiff` (`CHK-21`, `CHK-06`, `SEC-18`, `CHK-25`)

## Verified Facts & Architectural Invariants

1. **Why Host `os.fork()` Crashes/Corrupts File-Backed SQLite WAL (`EC-09` vs `CHK-21`):**
   - Forking a live Python process holding an open mid-transaction SQLite `PRAGMA journal_mode=WAL` connection (`BEGIN IMMEDIATE`) via host POSIX `os.fork()` shares underlying `.db`, `.db-wal`, and `.db-shm` inodes/locks and crashes **`16 / 16` (`100%`)** forked macOS `libsqlite3` child processes with `SIGSEGV` (`signal 11`).
   - Inside `wasmer-engine` (`vendor/wasmer-engine/lib/engine/src/entities/cow_vfs.rs`), `CowOverlayVfs` isolates every file in per-inode `Arc<Vec<u8>>` Copy-on-Write storage (`0` file payload bytes copied on `WorldSlot::fork_cow`, `10.33 µs` p50 fork latency, `92,661.3 branches/s`, `+21.08 KB` `ri_phys_footprint`/branch) and implements complete positional I/O (`fd_pread`, `fd_pwrite`, which MUST NOT mutate sequential FD offsets), `fd_filestat_set_size` (`ftruncate`), `fd_allocate`, and `path_rename`.
   - Validated across **`1,024` concurrent mid-WAL branches** on 16 threads (`512` `COMMIT` + `wal_checkpoint(TRUNCATE)` truncating `.db-wal` from `57,712 B -> 0 B`; `512` `ROLLBACK` + divergent schema/row writes): **`1,024 / 1,024` (`100%`) `PRAGMA integrity_check == 'ok'`** in `139.44 ms` (`7,343.5 branches/s`).

2. **Two-Level POSIX Descriptor Table & Anonymous Unlinked Inodes (`CHK-06`):**
   - Always separate descriptor numbers (`fds: BTreeMap<i32, VfsFdEntry>`) from open file descriptions (`open_files: BTreeMap<u64, VfsOpenFileDescription>`) so `fd_dup`, `fd_dup_min` (`F_DUPFD`), and `fd_renumber` preserve shared seek offsets across `fork_cow`, `rewind`, and `COWVFS01` / `.wchk` disk serialization (`17.57 ms` fresh-`Store` mid-WAL restore).
   - Unlinking or `rename`-overwriting an open regular file MUST decrement `nlink` to `0` while keeping the inode alive anonymously (`nlink == 0 && open_refcount > 0`) until the final open FD closes! Also note: `wasix-libc` `open(..., O_WRONLY)` clears `WASI_RIGHTS_FD_READ` without clearing `WASI_RIGHTS_FD_READDIR`, so regular-file read permission checks MUST test `WASI_RIGHTS_FD_READ` (not `FD_READDIR`).

3. **Authoritative WASI v1 Errnos & Pre-Allocation Resource Quotas (`SEC-18`):**
   - WASI preview1 numbers errnos alphabetically: **`WASI_EMFILE = 33`** (NOT Linux's `24`!), **`WASI_ENOSPC = 51`**, **`WASI_EFBIG = 22`**, `WASI_ENOTEMPTY = 55`.
   - `VfsResourceQuota` (`max_open_fds`, `max_single_file_bytes`, `max_overlay_bytes`, `max_overlay_entries`) MUST check limits before mutating buffers and MUST charge `nlink == 0` anonymous open inodes against `overlay_bytes_used` until `fd_close` so hostile guests cannot evade disk quotas by unlinking open files.

4. **Sub-Millisecond Time-Travel `WorldStateDiff` (`CHK-25`):**
   - `WorldSlot::diff_inspect` (`diff_world_slots`) skips unchanged files in `O(1)` via `Arc::ptr_eq`, hashes modified/created VFS files with `BLAKE3`, and scans `4 KiB` linear-memory chunks in `850.9 µs` p50 (`17.25 µs` `.to_json_pretty()`).
