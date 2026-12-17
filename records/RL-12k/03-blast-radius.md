# RL-12k · Train a CPU policy and check the complete incident holdout

Run the untrained model and four independent training processes on a fixed schedule. Save the adapter, audit every command, and evaluate each final policy on 200 separate cases with no retries.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | Record physical footprint and RSS after each group, independently for the worker and trainer. The process totals below refer to the trainer just before evaluation. Re-reading the saved adapter verifies each tensor. Final physical footprint and RSS were 2,646,167,296 and 2,468,528,128 bytes, then 2,607,369,648 and 2,151,661,568 bytes. |
| Determinism and branch isolation | Isolation | Fresh processes open seeded cases. Check slot cleanup after every update, balanced depths and matching tool work. Compare the replayed and restored runs on every group and each held-out transcript. |
| Security and escape surface | Security | Accept only existing bounded tool requests. Keep labels out of prompts. Use safe adapter serialization, validate the local SHA-256, refuse existing output folders and keep raw traces private. |
| Cross platform parity | Platform | This run covers an Apple M3 Max and CPU-only model execution. Page activity covers the whole machine. Linux and GPU results require other measurements. |
| Compiler tier compatibility | Compiler | Use the release incident worker from RL-21 and the same local WASIX fixtures across modes. This experiment does not change code generation. |
| Api and abi stability | Compatibility | Read the existing worker protocol. Save one CSV per granularity and retain a full version and weight manifest for each run. The collector validates case order, totals and model digests. |
| Hot path latency impact | Latency | Compare flat and shared-prefix group times over 119 warm updates. They use different learning rules. The replay control matches the shared-prefix learning rule. Include sampling, guest execution, grading and optimizer time. Warm p50 / p95 / p99 were 13,246,763,125 / 26,430,642,209 / 32,959,289,833 ns, then 5,045,371,834 / 7,099,845,875 / 8,242,647,125 ns. Throughput was 0.07 and 0.2 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Ten tests passed, including a saved live adapter, balanced cases, paired statistics, rejected input and retry counts.
- Ruff passed.
- Formatting passed.
- Five modes completed. Checked the actual adapter files, weight parity, group work and held-out traces.
- The repeated runs reproduced the scores, trajectories and adapter.
- The 40 synthetic lengths passed and impossible shared totals were rejected.

One seed with constrained commands on synthetic scenarios. A lower tool count did not reduce elapsed training time relative to replay. Results do not rank model families or establish a general learning advantage. The repeated independent training run overlapped unrelated rendering. Treat those timings as observations under background load.
