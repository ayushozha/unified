# LiveCodeBench Execution v2

Read the checked Execution v2 Parquet split on the host, export only sample IDs, code and inputs, and grade literal output predictions inside a WASIX Python guest. The [pinned upstream revision](https://huggingface.co/datasets/livecodebench/execution-v2/tree/ff6ea0e2a638001006ddcc41259eff23a4283fb2) is `ff6ea0e2a638001006ddcc41259eff23a4283fb2`. Keep the answer cache private and send only the public inputs to the evaluated policy.

## Run locally

Install the [Python SDK and guest fixtures](../../vendor/wasmer-next/lib/sdk/rl-python/images/README.md). Set `WASMER_TEST_FILES` and `WASMER_RL_WHEELS` as described there. The host interpreter also needs PyArrow. Use a private directory outside the repository for data and output files. From `benchmarks/leaderboards` run preparation once with network access.

```sh
export UNIFIED_TASK_CACHE="$HOME/.cache/unified/task-inputs"
python3 -B livecodebench.py prepare "$UNIFIED_TASK_CACHE"
```

Install PyArrow in the host environment to read the pinned Parquet input. Each exported row has `id`, `code` and `input`. Return an `id` and `answer` string containing the predicted Python literal. The guest accepts an optional `[ANSWER]` wrapper or a matching assertion. The report gives pass@1 as a percentage.

The following commands run offline. Write a complete prediction file before grading. Do not include reference data, duplicate IDs or extra fields.

```sh
python3 -B livecodebench.py export "$UNIFIED_TASK_CACHE" > prompts.jsonl
python3 -B livecodebench.py grade "$UNIFIED_TASK_CACHE" < predictions.jsonl
```

Use a bounded AST and literal evaluation only. Neither problem code nor model code is executed. Oversized, recursive, callable or unsupported expressions do not earn credit.

## Verification

From the repository root run `python3 -B benchmarks/wlk/execution_grading.py`. Each of two processes matched every reference and blank verdict across 11 passes over all 479 samples. See the [checked results](../../records/RL-28b/02-experiment-and-benchmark.json) for the full digests and process measurements.

| Metric | Batch of 100 | Batch of 479 |
|---|---:|---:|
| Guest setup, ms | 2105.62 | 2166.54 |
| First pass, ms | 596.87 | 121.47 |
| Warm p50 / p95 / p99, ms | 517.65 / 571.64 / 571.64 | 118.24 / 124.33 / 124.33 |
| Warm answers/s | 901.52 | 4131.69 |
| Final footprint / RSS, MiB | 430.72 / 630.47 | 474.66 / 705.02 |
| System swap-outs | 14488 | 0 |

One independent process per configuration on an Apple M3 Max. Each warm observation covers a full pass over 479 answers. There are ten warm samples per process. Upper percentiles therefore show the slowest pass. The memory readings cover the whole process. Swap-outs cover the entire system. The adapter covers the Execution v2 output prediction split. It excludes code generation, self-repair and other LiveCodeBench tasks. The workload alternates reference and blank predictions. No external model or public leaderboard submission is involved.
