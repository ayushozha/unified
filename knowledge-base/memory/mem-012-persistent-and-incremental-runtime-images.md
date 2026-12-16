# Memory Card `mem-012` — Persistent, Versioned, Compressed & Incremental `WorldSlot` Runtime Images (`ENG-08` / `CHK-13` / `CHK-14` / `CHK-15` / `CHK-19`)

## Core Invariant
Never persist raw contiguous Wasm linear memory dumps or unauthenticated snapshots:
1. Writing raw `used_pages * 64 KiB` wastes `50%+` disk I/O on zero sub-pages and faults every zero page physically into RAM on restore (`ri_phys_footprint` bloat).
2. Unversioned/unauthenticated snapshots risk OOM panics on truncated/corrupted inputs or ABI corruption across mismatched compilers/engines (e.g., `Singlepass` vs `Cranelift`, or unmetered vs `ENG-17` fuel-metered `Cranelift`).
Always use `wasmer_engine::WorldCheckpointArchive` (`.wchk`) for full pre-initialized runtime images (`ENG-08` / `CHK-13`) and `wasmer_engine::IncrementalWorldDelta` (`.wdlt`) for turn-by-turn differential checkpoints (`CHK-14`).

## Architectural Facts & Safety Rules
1. **Zero-fault sparse `4 KiB` hydration & CoW delta patching (`vendor/wasmer-engine/lib/vm/src/cow_memory.rs`):**
   - `CowMemoryBuffer::write_bytes` and `zero_range` require `&mut self` **before** wrapping in `Arc<CowMemoryBuffer>`, preserving lock-free immutability (`Send + Sync`) once shared in `WorldSlot`.
   - `WorldCheckpointArchive::restore` allocates zero-fill-on-demand virtual pages (`CowMemoryBuffer::allocate`) and writes only coalesced non-zero `4 KiB` chunk runs (`4,114 / 8,384` chunks on 8-instance CPython+NumPy+sklearn; `50.93%` elided, `0.00 MB` unintended zero-page physical faults).
   - `IncrementalWorldDelta::apply_to_parent` uses `CowMemoryBuffer::fork_cow_resized` (`mach_vm_remap(..., copy = TRUE)` on macOS) so unchanged prefix pages stay OS Copy-on-Write shared (`1.41 ms` p50 apply across `32.75 MiB`).
2. **Two-tier lossless compression (`CheckpointCompression` — `CHK-15`):**
   - `Lz4Fast` (self-contained `unsafe`-free pure-Rust LZ4 block codec; exponential-doubling `extend_from_within` handles periodic RLE overlaps safely): `7.78 MiB` (`4.21x` vs `32.75 MiB` committed, `1,236.9 MB/s` restore; `33.98 ms` fresh-`Store` ready = `15.16x` faster than `515.14 ms` cold boot; `48.27 ms` self-contained child OS process cold boot = `10.67x` faster).
   - `Zlib` (`flate2` / SIMD `zlib-rs` with `Read::take(expected_len + 1)` zip-bomb bound): `5.65 MiB` (`5.79x` vs committed, `22.64x` vs `128 MiB` virtual reservation).
3. **Incremental delta table elision & Merkle digest chain (`CHK-14` & `CHK-19`):**
   - Every `.wchk` and `.wdlt` verifies magic (`WCHKIMG\0` / `WCHKDLT\0`), `format_version = 1`, little-endianness, and a trailing 256-bit `BLAKE3` envelope MAC **before** trusting or allocating variable-length vectors, and validates `Engine::deterministic_id()` + `ARCH` on restore.
   - `WorldSlot` caches an inline `OnceLock<[u8; 32]>` `memory_group_digest` (`0` heap allocations, `0` cost when unused) combined with `blake3(encoded_ctx)` into a compression-invariant Merkle `world_state_digest`, enabling `O(1)` parent verification across multi-turn delta chains while eliding unchanged `18,905`-entry `FunctionTableSnapshot`s (`~227 KB -> 0 B`, yielding `384.68 KB` mean `Lz4Fast` / `295.86 KB` mean `Zlib` deltas = `20.71x` smaller than full `.wchk`).
