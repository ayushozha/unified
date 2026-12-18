# AGT-21 blast-radius review

- **Sub-feature:** `AGT-21` scale-to-zero hibernation. A world's memory is written to a `.whib` file and mapped back on demand when it wakes.
- **Overall risk:** MEDIUM. The engine change is additive and opt-in, but it maps user files into guest memory, which brings new failure modes (see 1 and 3).
- **Touched crates:** `wasmer-vm`, `wasmer-engine`, `wasmer8-omniworld` (benchmark only).

## What changed

1. `wasmer-vm` (`cow_memory/file_image.rs`, Unix only): `CowMemoryBuffer::map_file_private` maps a file range `MAP_PRIVATE | MAP_FIXED` into a fresh reservation. `fork_cow` and `overwrite_cow_from` re-map the same file when the source is an unmodified file mapping, so mounting a woken world stays lazy. Any write, scrub, growth or escaped pointer clears the "still equals the file" mark. Three file helpers: `drop_file_cache`, `ensure_hole` (macOS `F_PUNCHHOLE`, because APFS fills gaps under 16 MiB with real zero blocks) and `prefetch_file_range` (macOS `F_RDADVISE`, Linux `POSIX_FADV_WILLNEED`).
2. `wasmer-engine` (`entities/world_hibernation.rs`): `WorldSlot::hibernate_to_file` and `WorldSlot::wake_from_file`, the `.whib` format, `verify_hibernation_image`, typed `HibernationError`. Six private helpers in `world_checkpoint.rs` became `pub(crate)`; nothing else in WCHK changed.
3. Second pass, delta images: `WorldSlot::hibernate_delta_to_file` stores only the host pages that differ from a full base image, and `WorldSlot::wake_delta_from_file` maps the base and lays the changed pages over it (`CowMemoryBuffer::map_file_layers`, one `MAP_FIXED` range per changed extent). The base is opened once as `HibernationBaseImage` and shared by every world woken over it. A delta has the same world digest as a full image of the same world.
4. Second pass, Linux: `benchmarks/wlk/agt21_linux.py` boots a network-free Debian guest (ARM64 under HVF, x86-64 under TCG) following the SEC-22 helper, and runs the static tests and the CPython benchmark there.

## The eight dimensions

| # | Dimension | Verdict | Why |
| --- | --- | --- | --- |
| 1 | Memory and MMU safety | MITIGATED (MEDIUM) | Delta images add one mapping per changed extent over a mapped base; extents are checked (page-aligned, sorted, inside memory) before any mapping, and the base must match the delta's recorded digest and length. A mapped file that is truncated or rewritten by another process after wake raises `SIGBUS` or changes guest memory. Wake checks the exact file length before mapping, hibernate always writes a new file and `rename`s it over the old path (the old inode stays valid for live mappings; tested), and images are created `0600` with `O_EXCL`. The image directory must be private to the worker. The mapping is released with the reservation; zero-on-drop buffers are never treated as file-backed. |
| 2 | Determinism and branch isolation | SAFE (LOW) | Mappings are private: guest writes never reach the file and sibling worlds woken from the same image do not see each other's writes (unit test `maps_lazily_and_keeps_writes_private`, mixed-order tests). Full-state SHA-256 (linear memory plus encoded WASIX context) matched for all 16 real CPython worlds and after a `SIGKILL` and fresh-process wake. |
| 3 | Security and escape surface | MITIGATED (MEDIUM) | Every length is checked against the file before allocation, the header and metadata carry a BLAKE3 digest, arch and `Engine::deterministic_id` must match, and the caller's expected world digest is enforced. The default `Metadata` wake does **not** hash the 32 MB memory region (Firecracker and CRIU do not either); a flipped memory byte is only caught with `WakeVerification::Full` (about 19 ms). Digests are not keyed: on storage an attacker can write, use SEC-14 encryption or `Full` plus a keyed MAC (future work). |
| 4 | Cross-platform | MITIGATED (MEDIUM) | macOS arm64: all tests and benchmarks ran. Linux: the `wasmer-vm` `cow_memory` tests (28 passed, 1 ignored) and the engine `world_hibernation` tests (6 passed) ran in an ARM64 Debian 6.1 guest under HVF and in an x86-64 guest under TCG emulation, from static builds; the CPython benchmark ran in the ARM64 guest with every parity check passing and 35.3 MB of PSS and RSS released per world. The guest's image folder is tmpfs, so Linux fsync cost and cold-disk wake were not measured. Deltas are written at the host page size (16 KiB macOS, 4 KiB Linux) and are refused, not misread, on a host with larger pages. Non-Unix: unchanged. |
| 5 | Compiler tiers | SAFE (NONE) | No codegen or `VMContext` change. Images are bound to `Engine::deterministic_id`; a fuel-metered Cranelift engine refuses a plain Cranelift image (`image_from_another_engine_is_incompatible`). |
| 6 | Public API / C API / WASIX ABI | SAFE (LOW) | Additive only: new functions, types and constants. No existing signature changed. `tempfile` added as a `wasmer-vm` dev-dependency (already in the workspace lock). |
| 7 | Hot-path latency | SAFE (LOW) | One `Option` check in `fork_cow` and `overwrite_cow_from`. Existing `cow_memory` tests and the WCHK, multi-instance and table snapshot tests pass. After wake, steady-state requests run at the same speed as a world that never left RAM (0.037 vs 0.040 ms p50 on macOS, 0.041 vs 0.049 ms in the Linux guest, 20 requests each). Mounting a woken world on Linux takes the file-mapping branch, not the eager copy branch of `overwrite_cow_from` (mount p50 0.55 ms). |
| 8 | Clean revert | SAFE (NONE) | New files plus small additive edits; `git revert -m 1 <merge>` removes the whole feature. No data migration: `.whib` files are only produced by this code. |

## Known limits (not fixed here)

- A woken world's pages come from the file until written. If the file is deleted, the mapping keeps the inode alive; if it is truncated in place, the process can crash with `SIGBUS`. This is why images must live in a private directory.
- Durability (corrected in the second pass): the first pass said `F_FULLFSYNC` was not used. That was wrong. Rust's `File::sync_all` is `fcntl(F_FULLFSYNC)` on Apple platforms, so a durable image (the default) already survives power loss on macOS; on Linux it is `fsync`. The flush costs about 15 ms per hibernation on this Mac whether the image is 12 MB or 17 MB. With `durable: false` an image survives a process kill but not power loss.
- Delta images depend on their base file. Deleting or rewriting the base breaks every delta written against it (wake refuses a base whose digest differs).
- Delta images are still larger than compressed WCHK images (11.95 MB vs 6.72 MB per world here). Compressing extents would force wake to decompress into anonymous memory, which removes demand paging.
- The 64 KiB padding between metadata and memory is not covered by any digest; it is never read.
- S3 or other remote storage is out of scope; only local files are supported.

## Second-pass lint and tests

- `cargo clippy -p wasmer-vm -p wasmer-engine --tests` and `cargo clippy --release --tests` (OmniWorld) with the unified-ci nightly: no warnings in AGT-21 code (one `needless_update` in the new test was fixed). Pre-existing warnings in other files were left alone.
- `rustfmt` on the new and changed AGT-21 files.
- `wasmer-vm` lib 90 passed; engine `world_hibernation` 6 passed plus the five other snapshot suites unchanged; OmniWorld CPython hibernation test passed; the same tests pass in the two Linux guests.

## Third pass: working-set prefetch

- New calls: `CowMemoryBuffer::cached_ranges`, `CowMemoryBuffer::prefetch_ranges`, `WorldSlot::working_set`, `WorldSlot::prefetch_working_set`.
- They are hints. They read page-cache residency and call `madvise(MADV_WILLNEED)`; they never change guest memory, and a wrong or stale range list only costs a wasted read (EC-120).
- The whole-image and base-image read-ahead hints now run on a helper thread, so `wake` and `HibernationBaseImage::open` return before the read-ahead finishes.
- Each wake that uses a working set starts up to 8 short-lived threads. A host waking many worlds at once should expect that.
- Tests: macOS 15 + 7 passed; ARM64 and x86-64 Linux guests 29 + 7 passed (release builds). The debug build of the engine test program segfaults at startup in the ARM64 guest; not investigated.
