# Try one earlier state after a failed group

Rebuild the [incident worker](IncidentWorker.md) and use the [local model setup](LanguagePolicy.md). The worker reports its slot count when it starts. Ordinary rollouts still use nine slots. Recovery requires two more. From the checkout root run the following commands.

```sh
python3 -B -m pytest -q benchmarks/omniworld/test_incident_recovery.py
python3 -B benchmarks/wlk/retry_groups.py
```

Call `recover(worker, policy, case, seed, fork=3)` to save a two-turn window while sampling the common trunk. If all eight grades are identical below the maximum, find the nearest retained state with no failed actions. Retry once using fresh random streams. When no earlier state is healthy, keep the first group. A complete success, an incomplete grade or a variable group cannot trigger this retry.

The returned attempt exposes both the original group and the optional retry. The selected group is always the second one when available, even if its reward fell. Count all turns, grades and generated tokens in both groups. Errors from the worker terminate the run. The caller must not convert failures of the worker into private scores.

## Deliberate failure experiment

The [paired result](../../records/RL-21/02-experiment-and-benchmark.json) covers four compound incidents. The first group is deliberately forced to inspect, try an invalid settlement, retrain and submit. Each path then samples eight fresh Qwen continuations from the healthy state two turns earlier. The control opens the same case again and repeats the inspection. The worker with history restores it directly.

All command traces, public replies and grades matched. 4 of four injected failures recovered a spread of terminal grades. The live optimizer test also verified that eight zero grades could be followed by a nonzero adapter gradient. These cases measure a known failure mode. Its frequency in normal training is a separate question.

| Metric | Restart | Rewind |
|---|---:|---:|
| Public commands, including failures | 183 | 179 |
| Warm group p50 | 7.57 s | 7.65 s |
| Warm group p95 and p99 | 8.47 s | 8.57 s |
| Final trainer physical footprint / RSS | 2465.38 / 2526.75 MiB | 2466.46 / 2527.80 MiB |
| Final worker physical footprint / RSS | 919.50 / 1057.56 MiB | 923.60 / 1061.70 MiB |

There were only three warm groups per process, so both upper percentiles report the maximum. The measurements include the forced failure and every private grade. They exclude optimizer time. The system recorded 0 and 0 page compressions and 0 and 0 swapouts. Memory reclamation can affect the final readings.
