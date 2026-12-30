# Keep a shared Linux heap after a live turn

## Current behavior

Private main 81d8d91, `vendor/wasmer-engine/lib/vm/src/cow_memory.rs:1121` calls `CowMemoryBuffer::fork_cow` for the committed heap. The local branch starts at 6859f1f. Its `CowLinearMemory::snapshot_cow` at line 1208 still uses that call. In `cow_memory/linux.rs:134`, an exposed working pointer is ineligible for direct file reuse. `freeze` then creates a whole new file for each changed world. The common eight-branch test in CHK-12b rewinds to a fixed parent. It never saves a separate image after each active turn.

`benchmarks/omniworld/engine/src/live_load/tests.rs::measure_density` does save at each turn. Its smallest existing rung has 256 concurrent states. Use a smaller identical workload for an old/new comparison so both fit in a 2.5 GiB guest. Measure launch, restore, execution, capture, full response, process PSS and RSS. Keep the old binary from the fixture-only commit. Recheck every step, the open SQLite transaction and final state against a serial reference.

## Decision

[Linux pagemap](https://docs.kernel.org/admin-guide/mm/pagemap.html) provides flags for present, swapped and file-backed pages. `cow_memory/linux/dirty.rs::Reader` already probes and reads the current process. Reuse that code for a paused private mapping of the original immutable file only. A dense scan on every save scales with committed bytes. A write barrier would change compiler behavior. Keep a clean mapping of the origin plus bounded, private changed ranges. Copy private pages even when their new contents are entirely zero.

Only the construction of a fresh mapping may install a replacement view. For a live heap of the same size and origin, discard its old private pages using the existing [madvise path](https://man7.org/linux/man-pages/man2/madvise.2.html) and reapply retained ranges. A mutable pointer invalidates cached knowledge permanently. Keep the full snapshot and restore paths for incompatible mappings, unavailable counters, fragmentation, growth, scrubbing and errors. Do not alter the guest ABI, serialized checkpoints or unrelated platforms.

## Verification plan

Check nested saves, parent and sibling isolation, zero transitions, shape changes, raw pointer writes after restore, unrelated files, startup zeroing and fallback. Verify the entire committed prefix rather than a dirty-page count alone. Run independent Linux x86-64 and ARM64 memory tests. Use a bounded virtual Linux trial. Production physical-host latency remains open.
