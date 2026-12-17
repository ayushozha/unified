# CHK-11 · Reset just the pages written by an isolated Linux branch

## Current behavior

Private main 81d8d91 in `vendor/wasmer-engine/lib/vm/src/cow_memory.rs` lines 437–466 and 701–721 copies on rewind. The preceding CHK-12a branch identifies a proven private view of the exact same sealed file in `cow_memory/linux.rs::restore_original` lines 154–175. It currently discards even clean, resident mappings. `vendor/wasmer-next/lib/wasix/exec/src/pagemap.rs` lines 1–140 already issues a positional read per mapping and checks that Linux can identify private pages, but only for standalone WASIX fork. The engine cannot depend back on the higher level executor. Private PRs 7 and 8 and the Linear search did not identify a second engine path. PR 8's three review issues address persistent archive bounds, module identity and loader caching. They are separate from a live branch sharing a single sealed file.

## Approach

Adopt the existing Linux reader's probe and the [kernel pagemap documentation](https://docs.kernel.org/admin-guide/mm/pagemap.html). The useful property is whether a private file mapping now contains an anonymous copy. No physical addresses are needed. Coalesce consecutive present private pages and conservatively include swapped pages. Untouched file pages may stay resident. Keep the scan buffer fixed in size. Verify the descriptor belongs to this process. Use [MADV_DONTNEED](https://man7.org/linux/man-pages/man2/madvise.2.html) only on runs inside the range. Return the count to callers that explicitly request a selective reset. Preserve the original fast discard for ordinary sparse reads. A scan can be more expensive than a full discard when only a few pages are in use. Do not make it mandatory.

The alternative [soft-dirty reset](https://docs.kernel.org/admin-guide/mm/soft-dirty.html) alters every mapping in the process. That can invalidate another worker's tracking. Userfaultfd write protection needs kernel support and a fault handling thread. Neither mechanism is required for private views with an immutable origin.

## Scope and tests

Restrict page interpretation to correctly sized, exclusive, quiescent private views. Never infer ownership from a path or from an unrelated memory image. No changes to headers or guest ABI. Gracefully fall back on an unusable probe, changed origin, untrusted length, partial read, too many extents or failed discard. Keep scrub-on-drop. Check concurrent siblings, writes through pointers, no writes, exact counts, chunk boundaries, fragmented heaps, missing procfs, growth, dirty page isolation and full digests after repeated rewinds. Compare sparse and all-page readback using the same 32 branches on ARM Linux, and exercise correctness in x86-64 Linux and macOS. Keep Linux production timing an open question.
