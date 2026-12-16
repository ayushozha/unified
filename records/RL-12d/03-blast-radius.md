# RL-12d · Separate training and evaluation incidents

A seeded controller supplies 240 training and 200 held-out configurations in four balanced tiers. Evaluation reserves different schemas, timing, telemetry ranges, service fault variants and longer windows. The numeric world starts its first disputed batch at the configured incident.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | The controller keeps the case manifest outside the guest. One case is active at a time. System compression and swapping were present and RSS differs sharply from physical accounting. Final physical footprint and RSS were 484,656,184 and 129,777,664 bytes, then 433,538,128 and 129,089,536 bytes. |
| Determinism and branch isolation | Isolation | All cases had different final digests. Reset and fresh paths agreed on all transitions, claims, six tables, frame, generator and fitted estimators. The held-out distribution never enters a training update in this check. |
| Security and escape surface | Security | No private labels or target scores are part of the case descriptor. The host sends public settings only, using a byte call. Cases use a known order schema and validated integer probabilities. |
| Cross platform parity | Platform | macOS arm64 ran the optimized guest. Linux x86_64 and arm64 were not measured. The supplemental host stack remains a separate check. |
| Compiler tier compatibility | Compiler | Identical native guest builds ran both reset policies. No compiler or runtime flags were changed. |
| Api and abi stability | Compatibility | Standalone streams preserve the original starting batch. Numeric episodes use an uncontaminated opening before the scheduled shift. Existing seeds, labels and ledger interfaces remain available. |
| Hot path latency impact | Latency | The timer covers the entire episode, including initial fit and all action checks. Post-import rewind was slower. The two runs used fixed order under variable system pressure. Neither estimates a single rewind or the cost of an already fitted continuation. Warm p50 / p95 / p99 were 199,507,542 / 324,873,000 / 496,253,834 ns, then 380,967,167 / 802,180,167 / 1,015,827,417 ns. Throughput was 4.71 and 2.39 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 93 host tests passed, including held-out schema checks and identical streams with different contamination.
- Eight unit tests and the fleet integration test passed.
- No new diagnostics on changed lines.
- Rustfmt passed.
- Ruff checks passed.
- Python formatting passed.
- The complete trajectory digests agreed for every case.

This verifies the numeric case settings, not application patching, private grading or policy improvement. Ongoing memory pressure limits latency conclusions.
