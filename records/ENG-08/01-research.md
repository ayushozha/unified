# ENG-08, CHK-13, CHK-14, CHK-15 & CHK-19 Gate 1 Research — Persistent, Versioned, Compressed & Incremental `WorldSlot` Runtime Images

## 1. Upstream Files & Functions Inspected

1. **`vendor/wasmer-engine/lib/engine/src/entities/world_slot.rs` (`WorldSlot<C>`, `WorldExecutor`):**
   - `WorldSlot<C>` (`lines 25–160`) encapsulates a live WebAssembly execution world independent of any `Store`:
     - `memory: Arc<CowMemoryBuffer>` (`used_pages`, `reservation_pages`, `[0 .. used_pages * 65_536)` linear memory bytes)
     - `group: Arc<InstanceGroupSnapshot>` (`CHK-04`: per-instance `MutableGlobalsSnapshot` [`CHK-02`] + shared symbolic `FunctionTableSnapshot` [`CHK-03`] across all `1 + k` `dlopen`ed modules)
     - `modules: Option<Arc<[Module]>>` (in-process runtime module identity cache; omitted on disk and re-bound via `WorldExecutor::mount_slot_with_loader`)
     - `context: C` (embedder kernel/VFS overlay, open file descriptors, virtual clock, PRNG state, and `dlopen` relocation records).
   - Currently, `WorldSlot<C>` exists strictly in process virtual memory (`mach_vm_remap` / `mmap`); once the host process exits, pre-warmed runtime state (`Py_InitializeEx` + `import sqlite3, numpy, sklearn, markupsafe` + `dlopen` across 8 Wasm instances) must be re-executed from scratch (`~400–900 ms`).
2. **`vendor/wasmer-engine/lib/vm/src/cow_memory.rs` (`CowMemoryBuffer`, `RawRegion`):**
   - `CowMemoryBuffer::allocate(reservation_pages, initial_pages)` (`lines 538–588`) maps `[0 .. initial_pages * 64 KiB)` as `VM_PROT_RW` (`PROT_READ | PROT_WRITE`) zero-fill-on-demand virtual pages without faulting physical RAM frames until written, and `[initial_pages .. reservation_pages)` as `VM_PROT_NONE` (`PROT_NONE`).
   - `CowMemoryBuffer` currently exposes `as_slice(&self) -> &[u8]`, `fork_cow(&self)`, and `overwrite_cow_from(&mut self, &Self)`, but lacks pre-`Arc` sparse chunk hydration (`write_bytes`, `zero_range`) and Copy-on-Write resized forking (`fork_cow_resized`) needed to hydrate disk checkpoints without faulting zero pages and to apply incremental page deltas while keeping clean prefix pages OS Copy-on-Write shared.
3. **`vendor/wasmer-engine/lib/engine/src/entities/instance.rs` & `table/mod.rs` (`MutableGlobalsSnapshot`, `FunctionTableSnapshot`, `InstanceGroupSnapshot`):**
   - All three snapshot primitives already expose complete public getters (`module_global_count()`, `entries()`, `table_size()`, `instance_function_counts()`, `instance_globals()`, `tables()`) and strict two-pass validating constructors (`from_parts(...) -> Result<Self, String>`), rejecting out-of-bounds indices, unsorted slots, reference-typed globals, and mismatched `(num_imported_functions, total_functions)` signatures.
4. **`vendor/wasmer-engine/lib/engine/src/entities/engine/mod.rs` (`Engine::deterministic_id`):**
   - `Engine::deterministic_id(&self) -> String` (`lines 58–61`) returns the compiler/target/feature identity string (incorporating backend kind such as `cranelift` vs `singlepass`, target triple/CPU features, and deterministic fuel-metering ABI toggles from `ENG-17`).
5. **`vendor/wasmer-next/wlk/crates/checkpoint/src/lib.rs` & Workspace `Cargo.lock`s:**
   - `wlk/crates/checkpoint/src/lib.rs` is a 3-line empty placeholder (`//! Placeholder: the crate has no API yet`).
   - All three Cargo lockfiles (`vendor/wasmer-engine/Cargo.lock`, `vendor/wasmer-next/Cargo.lock`, and `benchmarks/omniworld/engine/Cargo.lock`) already vendor `blake3 v1.8.9` and `flate2 v1.1.11` (backed by SIMD-accelerated `zlib-rs v0.6.9`), allowing cryptographic 256-bit `BLAKE3` integrity digests and `Zlib` compression with zero network fetches.
6. **`benchmarks/omniworld/engine/src/py_vm.rs` (`KernelState`, `PySlotContext`, `DylinkModRecord`, `OverlayEntry`, `OpenFd`):**
   - `KernelState` (`lines 356–406`) separates the immutable shared `base_fs: Arc<BaseMemFs>` (`CPython 3.13.15` stdlib + `.so` wheels) from per-world mutable `overlay` (`File(Arc<Vec<u8>>)`, `Dir`, `Deleted`), `fds` (`path`, `is_dir`, `offset`, `append`), `next_fd`, `cwd`, `virtual_clock_ns`, `rng_state`, `stdout_buf`, `stderr_buf`, `env_vars`, and `dl_handles` (`DylinkModRecord`), paired with `cmd_buf_ptr: i32` in `PySlotContext`.

---

## 2. Quantitative Problem Analysis Across the 5 Coupled Capabilities

| Capability | Root Gap Before PR #8 | Architectural Requirement |
| --- | --- | --- |
| **`ENG-08` (`Pre-initialized runtime images`)** | Only `.wasmu` code artifacts exist; every new process re-runs `Py_InitializeEx` + Python `import numpy, sklearn, sqlite3` + 7 `dlopen` relocations (`~500–850 ms` cold boot). | Persist a post-initialization multi-instance `WorldSlot<C>` image (`.wchk`) alongside cached `.wasmu` modules so a fresh `Store` or fresh OS child process mounts directly into live 8-instance `CPython + NumPy + scikit-learn + SQLite` in low milliseconds (`10x–40x+` faster startup). |
| **`CHK-13` (`Persistent checkpoints`)** | `WorldSlot<C>` is purely in-RAM (`CowMemoryBuffer` + `InstanceGroupSnapshot`); dropping `Store`/`Process` loses all state. | Serialize and restore full multi-instance `WorldSlot<C>` state (linear memory + `1 + k` mutable global sets + symbolic `funcref` tables + caller-encoded `C`) to bytes or disk files (`Result<_, String>`). |
| **`CHK-14` (`Incremental checkpoints`)** | Saving a checkpoint after a 1-turn SQLite + NumPy mutation (`~48–160 KiB` dirtied) would re-serialize all `~30–45 MiB` of committed memory. | Diff `(parent_slot, child_slot)` at `4 KiB` sub-page granularity, emitting an `IncrementalWorldDelta` with only `zeroed_chunks` + compressed `dirty_chunks` + updated `InstanceGroupSnapshot` + `C`, linked cryptographically to `parent_state_digest`, and apply via OS CoW (`fork_cow_resized`) so clean pages stay shared. |
| **`CHK-15` (`Checkpoint compression`)** | Committed Wasm heaps (`30–45 MiB`) contain `30%–55%` zero `4 KiB` sub-pages and repetitive Python bytecode/heap structures. | Two-stage size reduction: (1) sparse `4 KiB` zero-chunk elision (`0` payload bytes stored, and zero pages left physically un-faulted on restore!) + (2) selectable lossless compression (`None`, pure-Rust `Lz4Fast` for `>1.5 GB/s` fast boot, and `Zlib` via `flate2`/`zlib-rs` for high-density storage). |
| **`CHK-19` (`Snapshot versioning`)** | Unversioned/unauthenticated raw memory dumps risk silent corruption, OOM allocation panics on truncated/malicious inputs, or ABI mismatches across compilers/engines. | Explicit binary header (`magic`, `format_version: u16`, `endianness`, `arch`, `Engine::deterministic_id()`, per-instance `(imported_fns, total_fns, global_count)` schema, compression-independent `world_state_digest: [u8; 32]`, and full-envelope `BLAKE3` MAC verified *before* payload allocation). |

---

## 3. Alternatives Considered

| Option | Description | Verdict |
| --- | --- | --- |
| **A. Raw contiguous `as_slice()` dump + `rkyv`/`serde` structs** | Dump all `used_pages * 64 KiB` raw bytes and serialize globals with `serde`. | **Rejected:** Writes tens of megabytes of zeros, faults every zero page physically into RAM (`ri_phys_footprint` bloat) upon restore, lacks incremental `4 KiB` delta chains, and introduces derive churn across core VM types. |
| **B. Benchmark-only persistence inside `benchmarks/omniworld`** | Implement `.wchk` files only inside `py_vm.rs`. | **Rejected:** Violates engine-first architecture; `wasmer-engine` embedders using `WorldSlot<C>` and `WorldExecutor` (`ENG-15`) would lack persistent images (`ENG-08` / `CHK-13`), incremental deltas (`CHK-14`), compression (`CHK-15`), and versioned integrity (`CHK-19`). |
| **C. Engine-Native `world_checkpoint` Module in `wasmer-engine` + Zero-Fault Sparse/CoW Helpers in `wasmer-vm` (Chosen)** | Add pre-`Arc` `write_bytes`, `zero_range`, and `fork_cow_resized` on `CowMemoryBuffer` (`wasmer-vm`), and implement `CheckpointCompression` (`None`, `Lz4Fast`, `Zlib`), `CheckpointHeader`, `WorldCheckpointArchive`, `DeltaHeader`, and `IncrementalWorldDelta` in `wasmer-engine` (`src/entities/world_checkpoint.rs`), wired directly onto `WorldSlot<C>` and consumed by `PySlotContext` in `py_vm.rs`. | **Chosen:** Zero zero-page faulting on restore, OS CoW-preserving incremental delta patching, multi-tier compression (`Lz4Fast` + `Zlib`), full `BLAKE3` envelope & parent-chain cryptographic verification, bounds-checked untrusted parsing (`0` panics), and zero changes to hot-path JIT codegen. |

---

## 4. Exact Design Chosen

### 4.1 `wasmer-vm`: Sparse Hydration & Resized CoW Fork Helpers (`vendor/wasmer-engine/lib/vm/src/cow_memory.rs`)
All mutation methods take `&mut self` on an owned `CowMemoryBuffer` **prior** to wrapping in `Arc<CowMemoryBuffer>`, preserving lock-free immutability and `Send + Sync` once shared:
- `pub fn write_bytes(&mut self, offset: usize, data: &[u8]) -> Result<(), MemoryError>`: Bounds-checks `offset + data.len() <= self.byte_len()` and copies non-zero sparse/dirty chunks in-place without touching surrounding zero-fill-on-demand virtual pages.
- `pub fn zero_range(&mut self, offset: usize, len: usize) -> Result<(), MemoryError>`: Bounds-checks `offset + len <= self.byte_len()` and zeroes chunks transitioned from non-zero in parent to zero in child during incremental delta application.
- `pub fn fork_cow_resized(&self, target_used_pages: Pages, target_reservation_pages: Pages) -> Result<Self, MemoryError>`: Allocates a buffer of `(target_reservation_pages, target_used_pages)` and Copy-on-Write remaps (`mach_vm_remap(..., copy = TRUE)` on macOS) `min(self.byte_len(), target_used_pages.bytes())` from `self`, leaving any newly grown pages `[self.byte_len() .. target_used_bytes)` as un-faulted zero-fill-on-demand `RW` pages and `[target_used_bytes .. reservation)` as `PROT_NONE`.

### 4.2 `wasmer-engine`: `world_checkpoint.rs` Wire Format & API (`CHK-13`, `CHK-14`, `CHK-15`, `CHK-19`, `ENG-08`)
- **Constants & Chunking:**
  - `WORLD_CHECKPOINT_MAGIC: [u8; 8] = *b"WCHKIMG\0"`
  - `WORLD_DELTA_MAGIC: [u8; 8] = *b"WCHKDLT\0"`
  - `WORLD_CHECKPOINT_FORMAT_VERSION: u16 = 1`
  - `CHECKPOINT_CHUNK_SIZE: usize = 4096` (`16` chunks per `64 KiB` Wasm page; max `1,048,576` chunks for the 4 GiB 32-bit Wasm address space).
- **Compression Tiers (`CheckpointCompression`):**
  - `None` (`tag = 0`): Sparse `4 KiB` non-zero chunks stored uncompressed.
  - `Lz4Fast` (`tag = 1`): Self-contained, `unsafe`-free pure-Rust LZ4 block codec over the contiguous non-zero/dirty `4 KiB` chunk stream (`>1.5–3.0 GB/s` decode throughput for ultra-low-latency `ENG-08` runtime image boot).
  - `Zlib` (`tag = 2`): SIMD-accelerated `flate2` (`zlib-rs`) compression over the sparse chunk stream for compact disk/network archival (`CHK-15`).
- **Two-Layer `BLAKE3` Cryptographic Verification (`CHK-19` & `CHK-14`):**
  1. **Envelope Digest (Trailing 32 bytes of every `.wchk` / `.wdlt` buffer):** `blake3::hash(&bytes[..bytes.len() - 32])`, verified in constant-time **before** trusting or allocating any variable-length arrays. Any bit flip or truncation fails immediately with `Err`.
  2. **Canonical Logical `world_state_digest: [u8; 32]`:** Domain-separated `BLAKE3` hash over `(used_pages, sparse (chunk_idx, 4 KiB bytes) canonical representation of linear memory, InstanceGroupSnapshot schema + globals + symbolic tables, encoded context C bytes)`. Identical across `None` / `Lz4Fast` / `Zlib` encodings, and used as `parent_state_digest` & `child_state_digest` in `IncrementalWorldDelta` so applying a delta onto the wrong parent slot fails deterministically!
- **Engine & Schema Compatibility (`CheckpointVerifyMode` / Strict Default):**
  - By default, `restore` and `apply_to_parent` verify `header.format_version == 1`, `header.endianness == 'L'`, `header.arch == std::env::consts::ARCH`, and `header.engine_deterministic_id == engine.deterministic_id()`, rejecting cross-compiler (`Singlepass` vs `Cranelift`) or incompatible ABI (`fuel`-enabled vs disabled) mixes cleanly with `Err(String)`.
  - Every `MutableGlobalsSnapshot`, `FunctionTableSnapshot`, and `InstanceGroupSnapshot` is rebuilt through `from_parts(...)`, enforcing ascending indices, value-type checks, and symbolic `(instance_ordinal, FunctionIndex)` bounds.

### 4.3 `benchmarks/omniworld/engine`: `PySlotContext` Serialization & Cross-Process Cold Boot (`--eng08-bench`)
- Add deterministic binary `PySlotContext::encode(&self) -> Result<Vec<u8>, String>` and `PySlotContext::decode(base_fs: Arc<BaseMemFs>, bytes: &[u8]) -> Result<Self, String>` in `py_vm.rs`, serializing `cmd_buf_ptr`, `overlay` (`File`, `Dir`, `Deleted`), `fds` (`path`, `is_dir`, `offset`, `append`), `next_fd`, `cwd`, `virtual_clock_ns`, `rng_state`, `stdout_buf`, `stderr_buf`, `env_vars`, and all `dl_handles` (`DylinkModRecord` + `sym_slots`), while re-attaching the shared read-only `Arc<BaseMemFs>` in `O(1)`.
- Add `--eng08-bench` (plus `--eng08-child-verify`) in `benchmarks/omniworld/engine` to benchmark 8-instance `CPython 3.13.15 + NumPy 2.5.1 + scikit-learn 1.8.0 + MarkupSafe 3.0.3 + SQLite 3.53.3`:
  1. Cold boot from scratch vs restoring `.wchk` (`Lz4Fast` and `Zlib`) into both a fresh `Store` and a **freshly spawned OS child process** (`Command::new(current_exe()).arg("--eng08-child-verify")`), executing `NumPy` SVD + `scikit-learn` `IntFloatDict` + `SQLite` transaction immediately with zero `Py_InitializeEx` or `import` calls.
  2. Raw virtual (`128 MiB`) vs committed `used_pages` vs sparse `4 KiB` bytes vs `Lz4Fast` & `Zlib` `.wchk` image sizes and MB/s throughput.
  3. 10-turn `IncrementalWorldDelta` chain (`Base -> Delta_1 -> ... -> Delta_10`) measuring delta byte size (`KB`), encode/apply latency (`µs`/`ms`), and `100%` SHA-256 + logical digest parity.
