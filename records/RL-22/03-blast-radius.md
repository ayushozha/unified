# RL-22 · Estimate the value of the command at the live fork

Group terminal grades by the first independently sampled program. Reuse the clipped optimizer on just the chosen tokens of that command.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | The action table holds at most eight command keys and eight terminal grades. Each measurement resets from one detached adapter copy. Learner and guest readings are recorded separately. Final physical footprint and RSS were 3,560,591,272 and 3,631,333,376 bytes, then 2,990,542,232 and 3,061,088,256 bytes. |
| Determinism and branch isolation | Isolation | The estimator requires a common prefix object, equal depths and the same first decision node. Grades with the same action but different futures share one mean. |
| Security and escape surface | Security | Only terminal grades from the existing trainer enter the estimate. Reject nonterminal groups, invalid returns and unrelated states. No new guest input or permission is needed. |
| Cross platform parity | Platform | CPU only on macOS arm64. No Linux, CUDA or MPS validation. |
| Compiler tier compatibility | Compiler | No runtime or compiler change. The real policy, reference and worker remain in the existing Python and release Rust paths. |
| Api and abi stability | Compatibility | The previous full-suffix estimator remains available. Only explicit train_turn callers opt into a local estimate. |
| Hot path latency impact | Latency | One operation includes eight independent continuations and one optimizer step. Each group begins at the same initial adapter and with a fresh optimizer. Only three warm groups per run. Timing changes may reflect system contention. Warm p50 / p95 / p99 were 10,561,383,292 / 11,959,645,833 / 11,959,645,833 ns, then 5,599,707,917 / 6,047,720,792 / 6,047,720,792 ns. Throughput was 0.11 and 0.19 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 12 tests passed including a live update.
- Ruff passed.
- Formatting passed.
- Returned command traces, grades and an updated adapter were checked.

The two estimators optimize different objectives. These isolated updates do not measure convergence or a holdout success rate.
