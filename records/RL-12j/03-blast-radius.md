# RL-12j · Train the language policy on full graded incidents

Run eight private-grade trajectories from a clean opening. Apply a CPU AdamW update to LoRA weights with per-trajectory normalized legal-token credit and exact KL against the disabled adapter.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | Run at most eight active lanes and a shared opening. Release the checkpoint for every completed lane and verify no live handles remain. The learner computes reference and policy logits on up to four distinct contexts at a time. Worker memory is separate from the trainer. Final physical footprint and RSS were 3,605,335,856 and 3,676,389,376 bytes, then 3,584,479,048 and 3,655,434,240 bytes. |
| Determinism and branch isolation | Isolation | Independent lane streams and immutable saved guest state separate the trajectories. The model observes public schema, prior command results and current service expressions. The controller receives each terminal grade. |
| Security and escape surface | Security | Only grammar-constrained commands enter the local guest. Model weights are pinned and loaded offline. Interruptions raise an error and stop the group. Grader and controller data are excluded from policy prompts. |
| Cross platform parity | Platform | Tested on macOS arm64 with four CPU threads. Linux and accelerators remain untested. |
| Compiler tier compatibility | Compiler | No engine change. The same release worker runs both modes with the same mounted packages. |
| Api and abi stability | Compatibility | Standalone trainer modules share the previous CPU policy and worker. No SDK, guest ABI or external service changes. |
| Hot path latency impact | Latency | One operation is a complete group of eight episodes and one optimizer update. Measurements include teacher scoring, the frozen reference, gradient propagation and AdamW. Three warm groups cannot estimate a production tail. Warm p50 / p95 / p99 were 10,721,347,375 / 16,491,546,500 / 16,491,546,500 ns, then 8,793,856,500 / 12,742,015,709 / 12,742,015,709 ns. Throughput was 0.08 and 0.1 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 10 tests passed including live grading and weight hashes.
- Ruff passed.
- Formatting passed.
- Both training processes passed the transcript, gradient and weight checks.

This proves multi-turn GRPO integration on four training cases. It does not estimate convergence, held-out task success or competitive performance. The serial control still uses the same worker checkpoints between turns.
