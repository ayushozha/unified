# AGT-21 · Scale-to-zero hibernation: research and plan

## 1. Problem

`SPECIFICATION.md` line 189: "Page inactive agents to NVMe/S3 and wake in <10 ms." Register gap: "Implement file-backed demand-paged checkpoint wake." Status before this work: Not Implemented.

Goal for this sub-feature: an idle world (real WASIX CPython with a live heap, SQLite state and an open file) holds no resident memory in the host process. On the next request it wakes in under 10 ms by mapping its saved image and faulting pages in on demand, instead of reading and decompressing the whole image.

Scope: local NVMe files only. S3 or any object store is out of scope here and is left for a later sub-feature (a remote image would be fetched to local disk first, or served through a page server).

## 2. What already exists (read on base `56c0e45f`)

| Code | What it does | Why it is not enough |
| --- | --- | --- |
| `vendor/wasmer-engine/lib/vm/src/cow_memory.rs` `CowMemoryBuffer::{allocate, fork_cow, overwrite_cow_from, fork_cow_resized, write_bytes}` and `os_cow::RawRegion` | Anonymous reservations. macOS copies with `mach_vm_remap(copy = TRUE)`, generic Unix copies with `memcpy`. | Every buffer is anonymous memory. Nothing can be backed by a file on disk, so a saved world must be read back into RAM. |
| `vendor/wasmer-engine/lib/vm/src/cow_memory/linux.rs` `freeze`, `View::map`, `share_initial`, `restore_original` | Linux only (CHK-12a/b, CHK-11). Freezes a heap into a sealed `memfd` and maps it `MAP_PRIVATE | MAP_FIXED` into a fresh reservation. | This is exactly the mechanism we need, but the backing is an in-memory `memfd`, so the bytes stay resident (or in swap). It never touches a persistent file. I follow its mapping pattern and safety rules. |
| `vendor/wasmer-engine/lib/engine/src/entities/world_checkpoint.rs` `WorldCheckpointArchive::{capture, from_bytes, restore}` (ENG-08/CHK-13/15/19) | Versioned, BLAKE3-authenticated, sparse, LZ4/zlib-compressed `.wchk` image. | `load_from_file` reads the full file, checks a digest over every byte, decompresses, then writes every non-zero chunk into fresh anonymous memory. Measured ENG-08 single-instance CPython+SQLite: 11.5 ms slot restore, 17.8 ms total ready. Cost scales with image size and every page becomes resident on wake. |
| `world_slot.rs` `WorldSlot`, `WorldExecutor::{checkpoint_slot, mount_slot}` | A world is `Arc<CowMemoryBuffer>` + `InstanceGroupSnapshot` (globals, tables) + embedder context. Mount = restore globals/tables, then `CowLinearMemory::rewind_from`. | Mount on macOS is lazy (`mach_vm_remap`), but on generic Unix `overwrite_cow_from` copies the whole heap. A file-backed snapshot needs a mapping path there too. |
| `benchmarks/omniworld/engine/src/py_vm.rs` `PySlotContext::{encode, decode}`, `PyWorldExecutor` | Encodes the WASIX kernel state (overlay VFS including SQLite files, open descriptors and offsets, clock, RNG, env, dlopen records). | Reused unchanged as the context payload. |
| Codex branch `feat/agt-03-suspend-world` (read only, `d59909bd`, `4264c655`) `vendor/wasmer-next/lib/sdk/world/src/persistence/suspend.rs` `World::suspend`, `SuspendedWorld::resume` | SDK-level single-use suspend into a private temp WCHK file, keeps the budget ledger and expected digest outside the guest. | Its own note says "Demand paging, process restart, arbitrary Python and external side effects are separate work." It resumes through the full WCHK read. AGT-21 is the engine primitive underneath. AGT-03's ownership/budget/`TransitionError` design is the right SDK foundation; later it can switch its `stage_checkpoint`/`restore_checked` calls to the new image without changing its API. I do not merge or rebase onto it. |
| `feat/agt-04/05/06` (read only) | Periodic checkpoints, worker recovery, persistent workspace at SDK level. | Not engine paging. No overlap with this change. |

Memory cards read: mem-005 (macOS `mach_vm_remap` vs Linux memfd), mem-011 (WorldSlot multiplexer), mem-012 (WCHK rules: verify before allocating, bound lengths), mem-014, mem-098/099/101 (Linux sealed private images), mem-023 (Darwin resident vs logical size), mem-026, mem-031.

## 3. How the best systems do it

- **Firecracker snapshot restore**: guest memory file is `mmap`ed `MAP_PRIVATE`; pages fault in from the page cache on first touch. Optional `userfaultfd` lets a handler serve pages from elsewhere. Restore of the VMM is a few ms; memory content is not checksummed. Needs KVM.
- **CRIU lazy-pages**: restores a process tree, then serves memory pages on demand via `userfaultfd` from a local or remote page server. Linux only, needs privileges.
- **REAP / FaaSnap** (research): record the working set touched after restore, then prefetch that set in one sequential read on the next restore. Cuts cold-cache page-fault storms.
- **Cloudflare Durable Objects / Fly machines suspend / Modal memory snapshots / E2B pause-resume**: hosted products. They pause whole VMs or isolates; published resume figures are in the tens of ms to seconds range. They cannot be run on this Mac, and I will not quote their marketing numbers as measured.

## 4. Options compared

1. **Keep WCHK, make it faster** (bigger LZ4 blocks, parallel decompress). Still reads and allocates every page on wake; idle RAM is zero but wake is O(image).
2. **`userfaultfd` page server** (CRIU style). Linux only, needs a handler thread, does not exist on macOS (the main dev and benchmark host).
3. **File-backed private mapping (chosen)**. Store raw memory page-aligned in a file, zero pages as sparse holes. On wake, verify a small authenticated header and metadata, then `mmap(MAP_PRIVATE | MAP_FIXED)` the memory region into a fresh reservation. The kernel faults pages from the page cache or NVMe on first touch; writes stay private (copy-on-write). Works the same on macOS and Linux, needs no privileges, and reuses the CHK-12a mapping pattern. Wake cost is O(metadata), not O(image).

## 5. Design

- **vm crate** (`cow_memory/file_image.rs`, Unix only, additive):
  - `CowMemoryBuffer::map_file_private(file: Arc<File>, offset, used_pages, reservation_pages)`: checks alignment and that the file is long enough (a short file would raise SIGBUS on touch), reserves, then maps.
  - `overwrite_cow_from` and `fork_cow`: when the source is an unmodified file-backed snapshot, map the same file range instead of copying. This keeps Linux mounts lazy too.
  - Any write through `write_bytes`, `zero_range`, `grow_to` or scrubbing clears the "file-backed" mark so a modified buffer is never mistaken for the file.
  - `drop_file_cache(&File)`: macOS `F_NOCACHE` on write, Linux `posix_fadvise(DONTNEED)`, so hibernated worlds can also leave the page cache.
- **engine crate** (`entities/world_hibernation.rs`, additive): `WorldHibernationImage` (`.whib`).
  - Layout: authenticated header (magic, version, arch, `Engine::deterministic_id`, page counts, memory offset/length, BLAKE3 of the raw memory, world-state digest, group + context metadata, header BLAKE3) padded to 64 KiB, then raw linear memory at a 64 KiB aligned offset. Zero 4 KiB chunks are left as holes.
  - `hibernate`: write to a private (0600, `O_EXCL`) temp file in the same directory, `fsync`, `rename`, `fsync` the directory. Returns a small receipt with the state digest. The caller drops the slot; nothing stays mapped.
  - `wake`: read the header, verify its BLAKE3 and every length before allocating, check arch, engine id, exact file length and the caller's expected digest (so a valid image of a sibling world is refused), decode globals/tables and context, then map memory. Typed `HibernationError`, never a panic.
  - Verification modes: `WakeVerification::Metadata` (default fast path: header, metadata, length and identity) and `WakeVerification::Full` (also hashes the whole memory region with `pread`, without mapping it). Firecracker and CRIU do not checksum memory at all; we do it either on wake or off the critical path with `verify_memory`. This trade-off is stated in the record.
- **No change** to WCHK, WorldSlot or any existing signature.

## 6. Tests and measurements planned

- Unit (vm, engine): mapping is lazy (resident bytes do not grow until touched), private writes do not reach the file, alignment/short-file refusals, header/metadata/memory corruption and truncation refused with typed errors, wrong engine/arch/digest refused, hole sparseness.
- Integration (omniworld, real CPython 3.13 WASIX + SQLite + an open file + a live heap): SHA-256 of the full guest fingerprint (heap, SQLite rows including an open transaction, file contents and offset, RNG) and of linear memory before hibernate and after wake; idle `ri_phys_footprint` and RSS for N live vs N hibernated worlds; wake in a freshly spawned process after the first process exited; 16 worlds woken in mixed order; continuing to run after wake.
- Benchmark against: kept-live in-RAM slot, ENG-08 WCHK restore, native CPython fork+SIGSTOP/SIGCONT, native pickle + SQLite backup restore (warm interpreter and cold process), native cold start. CRIU and Firecracker: check whether they can run in the local Linux guests.

## 7. Blast-radius hypothesis (before code)

- Memory/MMU: new `mmap` of user files. Risks: SIGBUS on truncated files (mitigated by length checks before mapping; a file truncated *after* mapping by another process is outside the threat model for a private directory and is documented), leaking mappings on error paths (reservation owned by `RawRegion` drops on error).
- Determinism: private mappings keep sibling worlds isolated; images are immutable (new file per hibernate, never edited in place).
- Security: image directory must be private; header is authenticated by digest, not by a key (same as WCHK; use SEC-14 encryption for untrusted storage).
- Cross-platform: Unix only; non-Unix keeps the current behaviour.
- Compilers: none touched.
- Public API: additive only.
- Hot path: one extra `Option` check in `overwrite_cow_from`/`fork_cow`.
- Revert: one merge commit.

## Second pass (same day)

What was asked: run on Linux, shrink images and hibernate time by reusing CHK-14/CHK-15, state durability plainly, and mark comparisons that cannot be won as not equivalent.

- **Existing code inspected.** CHK-14 `IncrementalWorldDelta::capture` / `apply_to_parent` (`world_checkpoint.rs`) diffs a child world against its parent at 4 KiB, links to the parent's digest and applies the delta by copying chunks into a forked buffer. CHK-15 compresses the chunk stream with LZ4 or zlib. Measured on one real world: 2,578 of 8,128 4 KiB pages (709 of 2,032 16 KiB pages) differ from the base; the CHK-14 delta is 10.6 MB raw, 3.5 MB LZ4, 2.4 MB zlib.
- **Why not reuse them as-is.** Both produce bytes that must be copied or decompressed into anonymous memory before the guest can read them, so wake would read and expand every changed page (WCHK LZ4 restore of this world: 18 to 23 ms). That breaks the demand-paged wake this feature exists for.
- **Design chosen.** Keep the CHK-14 idea (diff against the base the world started from, bind to the base digest) but store the changed host pages uncompressed, back to back and page-aligned, and map them over a mapping of the base image. The base is a normal full `.whib` image, opened once (`HibernationBaseImage`) and shared. Per-extent compression was rejected for the reason above.
- **Durability finding.** Rust's `File::sync_all` is `fcntl(F_FULLFSYNC)` on Apple platforms (checked in the toolchain's `library/std/src/sys/fs/unix.rs`), so the first pass's durable images were already power-loss safe on macOS; the first-pass note saying otherwise was wrong.
- **Linux.** The guest boot copies the pattern of `benchmarks/security/linux_guest.py` on `feat/sec-22-linux-outer-jail` (read with `git show`, not checked out).
