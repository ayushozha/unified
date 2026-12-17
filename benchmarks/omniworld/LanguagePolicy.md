# CPU policy for incident tools

Use the [SDK training environment and pinned local weights](../../vendor/wasmer-next/lib/sdk/rl-python/trl.md). The real-model tests also need the [incident worker](IncidentWorker.md). From the repository root, with `QWEN_ROOT`, `UNIFIED_INCIDENT_WORKER` and `UNIFIED_OMNI_FIXTURES` exported, run the following commands.

```sh
export HF_HUB_OFFLINE=1 OMP_NUM_THREADS=4 VECLIB_MAXIMUM_THREADS=4
python3 -B -m pytest -q benchmarks/omniworld/test_qwen_policy.py
python3 -B benchmarks/wlk/qwen_tools.py
```

The same verified Qwen2.5-0.5B-Instruct model and rank-eight LoRA configuration drive the SDK example and the incident policy. The CPU model has 494,032,768 frozen parameters and 3,293,184 trainable parameters. Its weights remain outside the repository.

The caller supplies public text and a finite set of complete tool strings. The tokenizer turns these into a tree of legal prefixes. Each branch uses the model's probability over just the legal next tokens. The decoder records every choice and its probability. A forced token has probability one. Each request gets its own random stream, or the caller can omit the streams for greedy generation.

The policy accepts SQL queries using the selected layout, supported Python operations and single-expression edits to three services. This constrains the Python syntax and available operators. No private tests, labels or service fault selectors are needed. Scores stay differentiable for learning. Tests compare projection onto legal tokens against full-vocabulary output.

## Measurements on Apple M3 Max

The [paired measurement](../../records/RL-12i/02-experiment-and-benchmark.json) used four CPU threads and separate processes. The SQL groups had a shared prompt. The other groups contained distinct observations. Both modes produced the same 200 complete commands and 3,535 tokens. The maximum difference in the 360 selected log probabilities was 0.00000114 or less.

| Metric | Eight serial calls | Batch of eight |
|---|---:|---:|
| Setup including imports | 6.26 s | 5.53 s |
| First group | 710.81 ms | 132.19 ms |
| Warm group p50 | 804.18 ms | 197.71 ms |
| Warm group p95 | 1429.96 ms | 577.77 ms |
| Warm group p99 | 1567.02 ms | 578.97 ms |
| Warm commands/s | 8.662 | 25.131 |
| Final physical footprint / RSS | 2319.85 / 2381.20 MiB | 2403.78 / 2465.31 MiB |

These timings are for 24 warm groups per process and exclude execution, grading and learning. The p99 is the largest warm observation in each run. Batching used another 83.93 MiB of physical memory at the end. System-wide compressions were 34,609 and 126,269, with 44 and 2,601 swapins. Neither interval saw swapouts. The operating system could have reclaimed other pages, so the memory delta is descriptive.
