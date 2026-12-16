# INF-09a · Live turn latency and resident world density

Both long-horizon reports now require every simulated turn to advance. Three checkpoint tests hold all modified worlds until the coordinator has sampled memory. The new load check separates restore, execution and save times across five worker counts.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Resident memory | All samples hold the worlds through the memory read. The first sixteen-worker run used 390 MiB physical and 410 MiB RSS after the third round. System compression occurred in ten trials. One trial's signed RSS change was negative. |
| Determinism and branch isolation | State checks | Every transition matched its serial reference. All runs reproduced one digest across the ordered final fingerprints and each restored transaction was open. |
| Security and escape surface | Isolation | Only the pinned local guest and fixed action space run in the test. No new guest imports, network access or host data. |
| Cross platform parity | Host coverage | Only macOS arm64 was exercised. Process memory uses the Darwin counters. The Linux capacity curve is unknown. |
| Compiler tier compatibility | Compiler settings | Used the existing optimized engine build, verified module and private cache. No compiler change or cross-tier performance claim. |
| Api and abi stability | Compatibility | The simulation, action set, memory limits and SDK are unchanged. Older reports preserve their field names. The live turn distribution is additive. |
| Hot path latency impact | Latency | The first one-worker and sixteen-worker runs below trade latency for throughput. Across three trials at each worker count, eight workers reached 4,111 turns/s at 4.90 ms p99. The old loop returned unchanged state after 23 turns and cannot provide a valid throughput comparison. Warm p50 / p95 / p99 were 754,687 / 1,264,639 / 1,822,719 ns, then 2,752,511 / 6,406,143 / 11,698,175 ns. Throughput was 1203.66 and 4809.84 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Release binary compiled.
- Five unit tests and the fleet integration test passed.
- Six extra pinned guest tests passed, including HTTP, checkpoint and serial replay.
- Original cycle stopped at 23. The corrected episode completed 1,000 turns with five matching checkpoints.
- Two tests reject incomplete sweeps and detect mismatches in the final trial.
- CHK-02 passed with the full horizon and 4,096 resident worlds.
- The 14,864-slot dynamic table test passed.
- Seven pinned extensions loaded and the multi-instance check passed.
- No diagnostic on new lines. There were 28 warning locations elsewhere.
- Ruff passed.
- Both Python files passed formatting checks.
- Fifteen fresh processes verified 184,320 transitions, 61,440 state fingerprints and all open transactions.
- The 4,096-world repeat preserved the original digest. The larger test verified 24,576 transitions.

The release trials shared a busy Mac with unrelated programs. System-wide compression and swapping were recorded. The test holds 4,096 slots for three rounds with eight action sequences. It excludes external inference, client queueing and network time. No sustained latency guarantee or competitor ranking follows.
