# RT-03 · Preallocate bounded linear-memory snapshot slots

## Existing behavior

On private main 81d8d91, `vendor/wasmer-engine/lib/vm/src/cow_memory.rs::CowLinearMemory::snapshot_cow` locks the working memory, forks its current prefix into a new compact region and wraps that region in a new Arc. The engine's `WorldExecutor::checkpoint_slot` builds an instance group, module list and application context around that snapshot. `WorldSlot::set_zero_on_drop` uses Rust's [Arc::get_mut](https://doc.rust-lang.org/std/sync/struct.Arc.html#method.get_mut) to change only a uniquely owned buffer. `CowMemoryBuffer::overwrite_cow_from` already handles page limits, growth and resetting a former tail. No snapshot slab turned up in the VM, engine, SDK, OmniWorld, RT chapter, local branch or private PR and Linear searches. The catalog calls RT-03 partial. The VM and engine indexes flag the raw mapping and shared memory areas. The Linux code copies the committed prefix. macOS remaps it.

## Decision

Add a caller-sized set of preallocated buffers with fixed page reservations. Reuse a buffer only when its Arc is unique, including the absence of weak handles. Never switch to allocating behind the caller's back when full. Keep the existing allocation path available. Share the rest of the world checkpoint capture so module, table, mutable global and context state are unchanged. Preallocation covers the memory slot, not all of the group metadata.

The pool retains a reference to idle slots. It cannot delay the scrub promised by zero-on-drop working memory, so that mode must use ordinary snapshot ownership. Check the flag under the existing memory lock, return an explicit unsupported-operation error, and keep the original API unchanged. A caller should dedicate the pool to a single trust boundary and drop it when the workload ends. No new unsafe code or platform remapping primitives are needed.

## Tests and limits

Check bounded capacity, zero pages, oversized captures, held snapshots, weak handles, address reuse, growth, shrink and remount across threads. Compare a fixed number of active snapshots against fresh compact allocation, checking every captured byte sequence and the original live memory. Measure the same changed pages, including the cost of releasing the earlier handle, in both processes. Include both Darwin memory metrics and percentiles. Run existing VM and world slot tests, plus the isolated Linux checks where available. This does not claim page-fault freedom, hard real-time execution or a universal speedup.
