# AGT-21 blast-radius review

- **Sub-feature:** `AGT-21` scale-to-zero hibernation. A world's memory is written to a `.whib` file and mapped back on demand when it wakes.
- **Overall risk:** MEDIUM. The engine change is additive and opt-in, but it maps user files into guest memory, which brings new failure modes (see 1 and 3).
- **Touched crates:** `wasmer-vm`, `wasmer-engine`, `wasmer8-omniworld` (benchmark only).

## What changed

1. `wasmer-vm` (`cow_memory/file_image.rs`, Unix only): `CowMemoryBuffer::map_file_private` maps a file range `MAP_PRIVATE | MAP_FIXED` into a fresh reservation. `fork_cow` and `overwrite_cow_from` re-map the same file when the source is an unmodified file mapping, so mounting a woken world stays lazy. Any write, scrub, growth or escaped pointer clears the "still equals the file" mark. Three file helpers: `drop_file_cache`, `ensure_hole` (macOS `F_PUNCHHOLE`, because APFS fills gaps under 16 MiB with real zero blocks) and `prefetch_file_range` (macOS `F_RDADVISE`, Linux `POSIX_FADV_WILLNEED`).
2. `wasmer-engine` (`entities/world_hibernation.rs`): `WorldSlot::hibernate_to_file` and `WorldSlot::wake_from_file`, the `.whib` format, `verify_hibernation_image`, typed `HibernationError`. Six private helpers in `world_checkpoint.rs` became `pub(crate)`; nothing else in WCHK changed.

## The eight dimensions

| # | Dimension | Verdict | Why |
| --- | --- | --- | --- |
| 1 | Memory and MMU safety | MITIGATED (MEDIUM) | A mapped file that is truncated or rewritten by another process after wake raises `SIGBUS` or changes guest memory. Wake checks the exact file length before mapping, hibernate always writes a new file and `rename`s it over the old path (the old inode stays valid for live mappings; tested), and images are created `0600` with `O_EXCL`. The image directory must be private to the worker. The mapping is released with the reservation; zero-on-drop buffers are never treated as file-backed. |
| 2 | Determinism and branch isolation | SAFE (LOW) | Mappings are private: guest writes never reach the file and sibling worlds woken from the same image do not see each other's writes (unit test `maps_lazily_and_keeps_writes_private`, mixed-order tests). Full-state SHA-256 (linear memory plus encoded WASIX context) matched for all 16 real CPython worlds and after a `SIGKILL` and fresh-process wake. |
| 3 | Security and escape surface | MITIGATED (MEDIUM) | Every length is checked against the file before allocation, the header and metadata carry a BLAKE3 digest, arch and `Engine::deterministic_id` must match, and the caller's expected world digest is enforced. The default `Metadata` wake does **not** hash the 32 MB memory region (Firecracker and CRIU do not either); a flipped memory byte is only caught with `WakeVerification::Full` (about 19 ms). Digests are not keyed: on storage an attacker can write, use SEC-14 encryption or `Full` plus a keyed MAC (future work). |
| 4 | Cross-platform | MITIGATED (MEDIUM) | macOS arm64: all tests and benchmarks ran. Linux: the code paths are shared (`mmap`, `posix_fadvise`), Linux keeps its sealed-memfd views and clears them before a file mapping. The engine and its tests cross-compile for Linux arm64. Linux tests were not run: there is no QEMU binary on this machine for the Linux guest. Non-Unix: the module is not compiled and behaviour is unchanged. |
| 5 | Compiler tiers | SAFE (NONE) | No codegen or `VMContext` change. Images are bound to `Engine::deterministic_id`; a fuel-metered Cranelift engine refuses a plain Cranelift image (`image_from_another_engine_is_incompatible`). |
| 6 | Public API / C API / WASIX ABI | SAFE (LOW) | Additive only: new functions, types and constants. No existing signature changed. `tempfile` added as a `wasmer-vm` dev-dependency (already in the workspace lock). |
| 7 | Hot-path latency | SAFE (LOW) | One `Option` check in `fork_cow` and `overwrite_cow_from`. Existing `cow_memory` tests and the WCHK, multi-instance and table snapshot tests pass. After wake, steady-state requests run at the same speed as a world that never left RAM (0.037 vs 0.037 ms p50 over 20 requests). |
| 8 | Clean revert | SAFE (NONE) | New files plus small additive edits; `git revert -m 1 <merge>` removes the whole feature. No data migration: `.whib` files are only produced by this code. |

## Known limits (not fixed here)

- A woken world's pages come from the file until written. If the file is deleted, the mapping keeps the inode alive; if it is truncated in place, the process can crash with `SIGBUS`. This is why images must live in a private directory.
- `F_FULLFSYNC` is not used on macOS: `sync_all` is `fsync`, which APFS may hold in the drive cache. Hibernate is crash-durable on Linux, best-effort on macOS.
- The 64 KiB padding between metadata and memory is not covered by any digest; it is never read.
- S3 or other remote storage is out of scope; only local files are supported.
