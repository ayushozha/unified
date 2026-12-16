# PAR-09b · Apply a shared limit before staging branches

Native SDK pools can share a nonblocking limit on active plus queued lanes. An optional process memory threshold checks the current sample before constructing a pool, resetting lanes or stepping them.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | The guard releases the whole batch on return, including errors. Sampling on the boundary cannot enforce the peak after a batch begins. Darwin compares both RSS and physical footprint. Linux uses approximate process RSS. Final physical footprint and RSS were 4,129,344 and 13,680,640 bytes, then 4,129,296 and 13,713,408 bytes. |
| Determinism and branch isolation | Isolation | A reservation does not move a Store between threads. Its atomic count is independent of guest state. A refused reset or step is free. An admitted trap still consumes execution credits. |
| Security and escape surface | Security | Only the host sets limits. Queue overflow is checked and bad RSS samples return errors. No guest path or network access was added. |
| Cross platform parity | Platforms | The release suite ran on macOS arm64. A separate emulated Linux x86_64 guest ran the five admission tests. No Linux latency measurements. Linux arm64 remains untested. |
| Compiler tier compatibility | Compiler | The existing Cranelift compiler, memory policy and guest instruction metering are unchanged. |
| Api and abi stability | API | Pool::new is unchanged. The optional method returns an existing I/O error of kind WouldBlock when saturated. No guest layout or ABI changes. |
| Hot path latency impact | Batch latency | Each sample measures a 64-lane batch on four threads. An enabled policy adds two atomic operations and one memory reading per batch. Results include scheduling noise and exclude client network delays. Per-run p99 varied from 0.91 ms to 2.17 ms across settings. A lower pooled p99 in this run does not establish a speedup. Warm p50 / p95 / p99 were 453,875 / 685,750 / 1,835,458 ns, then 449,792 / 677,042 / 1,095,666 ns. Throughput was 2016.05 and 2104.32 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Five policy tests, 28 existing tests, and two documentation examples passed. Two benchmark entry points require explicit invocation.
- The release check passed.
- No Clippy findings in the changed crate.
- Rustfmt passed.
- Ruff passed.
- Ruff formatting passed.
- All five checks passed in a private emulated Linux guest.
- 393,600 verified lane updates, zero mismatches.

Concurrent pools must share the same guard. The threshold controls admission and does not impose a hard ceiling on allocations, idle snapshots, or other processes. This SDK workload differs from long-lived Python plus SQLite environments.
