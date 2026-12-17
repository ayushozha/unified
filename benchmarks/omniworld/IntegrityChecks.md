# Private grading integrity checks

The incident worker accepts a small set of public commands. The private verifier receives evidence separately. A rejected attempt to inspect a protected path or interpreter facility marks only its own branch ineligible for credit. The private report contains a bounded category. It does not disclose rejected source text or private tests. Ordinary syntax and service errors can still receive independent component scores.

A failed interpreter identity check aborts the operation. The trainer must discard the failed operation instead of using a failed worker as a training signal. Restoring a clean sibling recovers its own status. The 40 controlled rejection fixtures exercise the permitted boundary. They do not establish the behavior of a general Python sandbox or an independent model evaluation.

## Reproduce

Use the [worker setup](IncidentWorker.md). Make separate release builds of the parent and this change. Set `UNIFIED_INCIDENT_BASE` to the earlier executable and `UNIFIED_INCIDENT_WORKER` to the rebuilt one. From the checkout root run the following commands.

```sh
python3 -B -m pytest -q benchmarks/omniworld/test_chronolab_integrity.py
python3 -B benchmarks/wlk/chrono_integrity.py
```

The [clean workload](../../records/RL-25a/02-experiment-and-benchmark.json) uses two workers per version in alternating order. Each worker restores one snapshot 32 times and runs four accepted public commands each time. The ordered results and the first and last private grade per worker must match. Boot, restore, hashing and private grading are excluded. The timed path includes the local pipe round trip and guest turn.

| Worker | Commands/s | p50 ms | p95 ms | p99 ms | Final footprint / RSS MiB | System swap-outs |
|---|---:|---:|---:|---:|---:|---:|
| Prior | 31.58 | 28.19 | 49.24 | 51.65 | 902.09 / 1039.55 | 0 / 0 |
| Checked | 33.57 | 26.89 | 45.62 | 49.31 | 902.86 / 1040.35 | 0 / 0 |

Each row contains 254 warm observations. Memory is sampled after releasing the final snapshot. Swap-outs show both runs and include unrelated processes. Results cover one clean command sequence on this host.
