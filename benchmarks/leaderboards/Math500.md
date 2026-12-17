# MATH-500

Prepare the pinned OpenAI PRM800K split and grader, export only the problems and score complete final-answer files inside a private WASIX Python guest. The [pinned upstream revision](https://github.com/openai/prm800k/tree/7ecc794703b2877f63226f2477a49b34f9b25163) is `7ecc794703b2877f63226f2477a49b34f9b25163`. Keep the answer cache private and send only the public inputs to the evaluated policy.

## Run locally

Install the [Python SDK and guest fixtures](../../vendor/wasmer-next/lib/sdk/rl-python/images/README.md). Set `WASMER_TEST_FILES` and `WASMER_RL_WHEELS` as described there. Use a private directory outside the repository for data and output files. From `benchmarks/leaderboards` run preparation once with network access.

```sh
export UNIFIED_TASK_CACHE="$HOME/.cache/unified/task-inputs"
python3 -B math500.py prepare "$UNIFIED_TASK_CACHE"
```

Exported rows contain `unique_id` and `problem`. Return one `unique_id` and one `answer` string per line. Supply the final expression only, at most 256 UTF-8 bytes. The report includes per-case verdicts, a count of unscored cases and accuracy as a fraction.

The following commands run offline. Write a complete prediction file before grading. Do not include reference data, duplicate IDs or extra fields.

```sh
python3 -B math500.py export "$UNIFIED_TASK_CACHE" > prompts.jsonl
python3 -B math500.py grade "$UNIFIED_TASK_CACHE" < predictions.jsonl
```

Use the pinned upstream normalizer and grader. Only bounded arithmetic can reach the symbolic parser in the guest. An unresolved expression blocks aggregate accuracy and returns exit status 2.

## Verification

From the repository root run `python3 -B benchmarks/wlk/math500_grading.py`. Two fresh processes matched every expected verdict in 11 passes over 500 reference and blank inputs each. See the [checked results](../../records/RL-28a/02-experiment-and-benchmark.json) for the full digests and process measurements.

| Metric | Batch of 100 | Batch of 500 |
|---|---:|---:|
| Guest setup, ms | 2878.25 | 2572.97 |
| First pass, ms | 1193.95 | 261.16 |
| Warm p50 / p95 / p99, ms | 1178.14 / 1253.02 / 1253.02 | 237.92 / 262.80 / 262.80 |
| Warm answers/s | 419.83 | 2077.6 |
| Final footprint / RSS, MiB | 397.22 / 360.63 | 317.55 / 552.13 |
| System swap-outs | 5584 | 0 |

One independent process per configuration on an Apple M3 Max. Each warm observation covers a full pass over undefined answers. There are ten warm samples per process. Upper percentiles therefore show the slowest pass. The memory readings cover the whole process. Swap-outs cover the entire system. The measurement uses exact reference answers or blanks. It includes normalization and excludes the cost of a symbolic fallback. The bounded parser can decline expressions accepted by an unconstrained grader. No external model or public leaderboard submission is involved.
