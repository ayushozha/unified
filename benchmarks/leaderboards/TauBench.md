# Tau-bench transcript replay

Load the pinned retail and airline test environments with separate agent and simulator views. Use recorded simulator replies to reconstruct the task from a clean database and grade complete transcripts. The [pinned upstream revision](https://github.com/sierra-research/tau-bench/tree/59a200c6d575d595120f1cb70fea53cef0632f6b) is `59a200c6d575d595120f1cb70fea53cef0632f6b`. Keep the answer cache private and send only the public inputs to the evaluated policy.

## Run locally

Install the [Python SDK and guest fixtures](../../vendor/wasmer-next/lib/sdk/rl-python/images/README.md). Set `WASMER_TEST_FILES` and `WASMER_RL_WHEELS` as described there. Use a private directory outside the repository for data and output files. From `benchmarks/leaderboards` run preparation once with network access.

```sh
export UNIFIED_TASK_CACHE="$HOME/.cache/unified/task-inputs"
python3 -B tau_adapter.py prepare "$UNIFIED_TASK_CACHE"
```

Use zero-based task indices, 0 through 114 for retail and 0 through 49 for airline. Give `setup` only to the agent and `simulator` only to the trusted user simulator. Supply a JSON array containing 1 to 64 steps in at most 128 KiB. Each step has `name` and `kwargs`. A `respond` action also needs a recorded simulator `reply`. Feed only verified replies into the controller, never a self-reported reward or reply from the agent.

The following commands run offline. Supply the transcript before replay. Use grade only after the episode finishes.

```sh
python3 -B tau_adapter.py setup "$UNIFIED_TASK_CACHE" retail 0 > agent.json
python3 -B tau_adapter.py simulator "$UNIFIED_TASK_CACHE" retail 0 > simulator.json
python3 -B tau_adapter.py replay "$UNIFIED_TASK_CACHE" retail 0 < actions.json
python3 -B tau_adapter.py grade "$UNIFIED_TASK_CACHE" retail 0 < actions.json
```

Use the pinned simulator and task state in a fresh offline guest. Require strict field names, bounded inputs and complete episodes. Keep target actions and the user brief outside the public setup response.

## Verification

From the repository root run `python3 -B benchmarks/wlk/tau_replay.py`. The incremental and complete transcript paths matched on ordered tool outputs, stops and reward for six retail transcripts each. A missing exchange received zero credit. See the [checked results](../../records/RL-28d/02-experiment-and-benchmark.json) for the full digests and process measurements.

| Metric | Prefix and final replay | Final replay only |
|---|---:|---:|
| Guest setup, ms | 2499.36 | 2199.15 |
| First pass, ms | 1546.22 | 1121.68 |
| Warm p50 / p95 / p99, ms | 1022.54 / 1029.10 / 1029.10 | 583.40 / 642.84 / 642.84 |
| Warm transcripts/s | 0.99 | 1.68 |
| Final footprint / RSS, MiB | 387.05 / 658.64 | 395.89 / 664.11 |
| System swap-outs | 0 | 0 |

One independent process per configuration on an Apple M3 Max. Each warm observation covers one complete transcript. There are five warm samples per process. Upper percentiles therefore show the slowest pass. The memory readings cover the whole process. Swap-outs cover the entire system. The adapter checks supplied transcripts from the original Tau-bench test environments. Its fixture has a calculator call and a response, with no exchange. The expected reward is zero. It does not generate user messages or establish a live model pass rate. No external model or public leaderboard submission is involved.
