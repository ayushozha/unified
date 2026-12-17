# CHK-12a · Share a frozen Linux snapshot across new memory instances

## Checked baseline

Private main 81d8d91 and merged PR 7 use a complete byte copy in `vendor/wasmer-engine/lib/vm/src/cow_memory.rs::os_cow::RawRegion::fork_cow_compact` and `overwrite_cow_from` on Unix other than macOS. The macOS implementation remaps pages. `CowLinearMemory::from_snapshot` first creates a fresh reservation and then copies the snapshot into it. The SDK's separate WASIX initialization logic in `vendor/wasmer-next/lib/wasix/exec/src/base.rs::Base::freeze` already seals a memory file and maps private views of it. It does not provide a base to the engine's runtime snapshots. PR 7 had no review comments. The private PR list and Linear search found no follow-up for CowLinearMemory.

## Design

Reuse the existing Linux sealed-file pattern and [Wasmtime's backing image design](https://github.com/bytecodealliance/wasmtime/blob/main/crates/wasmtime/src/runtime/vm/cow.rs). The [Linux memfd manual](https://man7.org/linux/man-pages/man2/memfd_create.2.html) documents anonymous files and sealing. Write the used bytes once, skipping zero blocks. Map writable private views for fresh instances and compact children. Only replace ranges belonging to a fresh unexposed reservation. Drop the incomplete region on failure. Preserve the original byte-copy implementation for unavailable memory files, private scrubbing and non-Linux platforms. Record the shared file identity separately from whether an image still represents the current bytes. A mutable pointer can outlive a call. Permanently revoke reuse as an immutable source as soon as a pointer escapes. Do not invalidate on safe reads.

For a branch returning to its own unchanged parent, discard private copies with [MADV_DONTNEED](https://man7.org/linux/man-pages/man2/madvise.2.html). Restore the byte-copy path for unrelated or modified sources, changed size, and failures. Preserve the base address of every published memory and the inaccessible guard. Tracking just the dirty extents is a later change. Do not clear process-wide dirty flags. Do not use raw timing under emulation as a native Linux service objective.

## Checks

Exercise initial content, concurrent siblings, parent and child writes, raw pointer escape, same-size and different-parent rewinds, grow/shrink, scrubbing, unavailable-file fallback and descriptor lifetime. Compare bytes and costs with a plain copy. Verify macOS continues through its existing path and run the Linux functional cases in the local kernel guest. Inspect real Linux process memory separately from Darwin host footprint and RSS.
