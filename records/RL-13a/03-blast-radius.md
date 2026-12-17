# RL-13a · Backpropagate through eight real continuations of a saved incident

Sample a common command prefix. Compare recomputing its public effects with restoring it directly. Exclude every shared choice from the language-model gradient.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | At most nine saved handles are live, including the root. Superseded snapshots are replaced. Every completed training group is checked for leaked handles. Worker footprint and RSS are separate from the learner. Final physical footprint and RSS were 3,576,074,056 and 3,646,423,040 bytes, then 3,569,127,216 and 3,639,476,224 bytes. |
| Determinism and branch isolation | Isolation | Slot zero names either the clean opening or the common prefix. Replay verifies every prefix response before accepting the reconstructed state. The continuation streams are independent of the trunk and each other. |
| Security and escape surface | Security | No policy text is interpreted by the trusted interface. Replayed mismatches and terminal branch points end the group without recording grades. Commands stay inside the existing grammar. |
| Cross platform parity | Platform | Four CPU threads on macOS arm64 using an offline local model and verified guest fixtures. Other operating systems have not run these training cases. |
| Compiler tier compatibility | Compiler | No engine or compiler flags changed. One optimized binary supplies both paths. |
| Api and abi stability | Compatibility | The default fork depth remains zero. Regression tests run a complete flat update with the same interface. |
| Hot path latency impact | Latency | Each sample includes a full eight-member group, terminal grading and a CPU optimizer step. Only three warm observations per mode are available. This does not isolate checkpoint latency. Warm p50 / p95 / p99 were 12,996,656,583 / 14,666,092,375 / 14,666,092,375 ns, then 12,951,358,750 / 14,634,698,250 / 14,634,698,250 ns. Throughput was 0.09 and 0.09 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 19 passed including live tree and flat training.
- Ruff passed.
- Formatting passed.
- Both paths matched on traces, training and expected work saved.

Both controls run inside the same guest backend. These cases exercise the training algorithm, with no claim about generalization, other runtimes or statistically significant timing differences.
