# CI-03 · Release file quota when a shared write fails

The main implementation in vendor/wasmer-next/wlk/crates/vfs-mem/src/data.rs
reserves space per block in Data::charge and inserts the ranges before
Data::write has extended, resized or written the backing. Those paths all use
the question-mark operator and leave early on a host error. Data::write_blocks
has a separate heap path. quota.rs::Charge::charge_blocks reserves space and
quotas, Charge::release_blocks gives both back. crates/pages/src/lib.rs uses
this paired pattern in BudgetedPages::resize. Use that existing wrapper and
CountingBudget from tests.rs to force a real resizing failure on both hosts.

The Darwin fix gives an unrepresentable growth a well-defined limit. A failed
write must return that error, leave file bytes and the old size intact, and
return only the space it newly reserved. Charge blocks in order to retain
short-write semantics. Delay inserting the covered range until the backing
reports success. No copy of the entire old allocation map is needed. Keep the
heap path unchanged. Test overlap with existing blocks, retries after failure,
empty files, end-of-range overflow and ordered partial writes. Benchmark
shared-file writes with sparse offsets and quota failures, recording both
resident memory and physical footprint. This is a correctness fix, not a
separate capability.
