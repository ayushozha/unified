# Mid-episode language training

Use the [local training setup](GroupTraining.md) and run the following from the repository root.

```sh
python3 -B -m pytest -q benchmarks/omniworld/test_incident_tree.py benchmarks/omniworld/test_incident_grpo.py
python3 -B benchmarks/wlk/tree_training.py
```

Set `fork` on `rollout` to 1, 2 or 3 to share that many commands. A dedicated random stream generates those commands once. A terminal state cannot become a branch point. Each active lane then samples its own continuation using a separate random stream. The private grade weights the choices in that continuation. Shared commands receive no gradient. The trainer uses the same optimizer as [flat training](GroupTraining.md).

With `replay=True`, the first lane keeps the result of the original prefix. Seven more lanes restore the clean opening and replay those same commands. A single mismatched public response aborts the group. With sharing, each lane restores the saved state directly after the prefix. Slot zero is the shared image and the other eight slots hold the independent continuations between batched decisions.

## Paired updates on Apple M3 Max

[Raw measurements](../../records/RL-13a/02-experiment-and-benchmark.json) cover four eight-lane training groups. Both modes shared the same model, opening and sampling seeds. The prefix lengths were 1, 1, 3 and 2. All 32 pairs matched on commands, public replies and private grades. Both training runs optimized 212 independently sampled decisions and ended with the same adapter digest.

| Metric | Replay prefix | Restore prefix |
|---|---:|---:|
| Public commands | 166 | 117 |
| Startup | 17.10 s | 18.21 s |
| Sampling, execution and grading | 25.12 s | 24.93 s |
| Learning | 18.75 s | 18.97 s |
| Entire four-group run excluding startup | 43.87 s | 43.89 s |
| Episodes/s with learning | 0.729 | 0.729 |
| Warm group p50 | 13.00 s | 12.95 s |
| Warm group p95 and p99 | 14.67 s | 14.63 s |
| Final trainer physical footprint / RSS | 3410.41 / 3477.50 MiB | 3403.78 / 3470.88 MiB |
| Final worker physical footprint / RSS | 919.61 / 1057.69 MiB | 912.44 / 1050.50 MiB |

There were only three warm groups. Their p95 and p99 each describe the maximum. Both modes used a single worker and the same live checkpoint machinery to interleave continuation calls. System-wide page compressions were 0 and 97359. Swapouts were 0 and 0. Memory reclaimed during each run can affect the final readings. Actual timing includes the model and grading. The 49 eliminated calls are a deterministic work count. These four updates do not establish task generalization.
