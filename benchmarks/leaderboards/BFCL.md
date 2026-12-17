# BFCL v4 Python and relevance

Prepare eleven Python and relevance categories, export opaque IDs and score decoded calls privately with the pinned Python checker. The [pinned upstream revision](https://github.com/ShishirPatil/gorilla/tree/6ea57973c7a6097fd7c5915698c54c17c5b1b6c8) is `6ea57973c7a6097fd7c5915698c54c17c5b1b6c8`. Keep the answer cache private and send only the public inputs to the evaluated policy.

## Run locally

Install the [Python SDK and guest fixtures](../../vendor/wasmer-next/lib/sdk/rl-python/images/README.md). Set `WASMER_TEST_FILES` and `WASMER_RL_WHEELS` as described there. Use a private directory outside the repository for data and output files. From `benchmarks/leaderboards` run preparation once with network access.

```sh
export UNIFIED_TASK_CACHE="$HOME/.cache/unified/task-inputs"
python3 -B bfcl.py prepare "$UNIFIED_TASK_CACHE"
```

Each exported row includes `id`, `question` and `function`. Return `id` and `calls`, a list of at most 32 decoded calls. Each entry maps one native function name to its argument object. Use `[]` for abstention. One JSON line must fit in 16 KiB. The report gives accuracy per category, withholding a category if any score is missing.

The following commands run offline. Write a complete prediction file before grading. Do not include reference data, duplicate IDs or extra fields.

```sh
python3 -B bfcl.py export "$UNIFIED_TASK_CACHE" > prompts.jsonl
python3 -B bfcl.py grade "$UNIFIED_TASK_CACHE" < predictions.jsonl
```

Pinned checker functions compare Python argument trees or relevance. The import prelude supplies only the Python native-name configuration. No proposed function is invoked. Prompts and identifiers are sorted independently of the source labels.

## Verification

From the repository root run `python3 -B benchmarks/wlk/bfcl_grading.py`. Two batch sizes matched every expected verdict across 11 passes over 1,000 non-live Python cases per process. The full split test also checked abstentions across 3,491 examples. See the [checked results](../../records/RL-28c/02-experiment-and-benchmark.json) for the full digests and process measurements.

| Metric | Batch of 64 | Batch of 128 |
|---|---:|---:|
| Guest setup, ms | 1961.22 | 1706.72 |
| First pass, ms | 1658.57 | 839.58 |
| Warm p50 / p95 / p99, ms | 1680.80 / 1771.19 / 1771.19 | 857.45 / 878.56 / 878.56 |
| Warm answers/s | 592.1 | 1169.93 |
| Final footprint / RSS, MiB | 376.86 / 649.56 | 415.88 / 579.94 |
| System swap-outs | 0 | 0 |

One independent process per configuration on an Apple M3 Max. Each warm observation covers a full pass over 1000 answers. There are ten warm samples per process. Upper percentiles therefore show the slowest pass. The memory readings cover the whole process. Swap-outs cover the entire system. Selected BFCL v4 categories cover 3,491 cases. The throughput check only uses 1,000 non-live Python calls with reference and empty predictions. Java, JavaScript, multi-turn and agent tasks are outside this adapter. No overall BFCL score is computed. No external model or public leaderboard submission is involved.
