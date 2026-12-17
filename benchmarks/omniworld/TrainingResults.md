# CPU training and performance on unseen incidents

Start with the [worker](IncidentWorker.md) and [CPU model](LanguagePolicy.md). Keep the model, adapters, temporary checkpoints and event logs outside the checkout. From the root, run these commands with the three fixture variables exported and an unused output path.

```sh
export HF_HUB_OFFLINE=1 OMP_NUM_THREADS=4 VECLIB_MAXIMUM_THREADS=4
python3 -B -m pytest -q benchmarks/omniworld/test_incident_training.py
python3 -Bu benchmarks/wlk/training_curves.py "$HOME/.cache/unified/incident-runs"
```

Use `--collect-only` on the same path to verify existing outputs and rebuild the tables. [All measurements](../../records/RL-12k/02-experiment-and-benchmark.json) contain hashes, package versions, timing and system page activity. The [learning series](../../records/RL-12k/learning.csv) has 480 rows. The [evaluation series](../../records/RL-12k/evaluation.csv) has 1,000 rows.

## What changed

One frozen Qwen2.5-0.5B-Instruct model, one starting rank-eight adapter and a fixed seed of 17. Each of the four training processes sampled eight trajectories per group on the same 120 distinct training incidents. The schedule balances the four [tiers](Scenarios.md) and depths one through three. The model chooses from a constrained tool grammar. All runs use four CPU threads, the [same optimizer settings](GroupTraining.md), fresh processes and the same worker binary.

- Independent samples from the opening and trains on choices throughout the trajectory.
- Replay samples a common prefix once, reissues its commands in seven other lanes and trains on the first independent decision in each continuation.
- Shared restores the guest directly at the branch point with the same learning rule as replay.
- Retry can [retry a flat group](RetryGroups.md) from an earlier healthy step. At depth zero it uses independent credit. Every attempt counts toward time and commands. The optimizer sees the last group, regardless of its score.

## Held-out results

Each model had a single greedy attempt on 200 separate synthetic incidents. A solve requires a private grade of exactly 2. Each tier has 50 incidents. Inference time here includes opening the case, generating and executing all commands and grading.

| Policy | Solved | Mean grade | Orders | Reports | Service | Compound | Calls | Seconds |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Untrained | 0 | 1 | 0 | 0 | 0 | 0 | 1123 | 317.37 |
| Independent | 99 | 1.697 | 50 | 49 | 0 | 0 | 1448 | 489.82 |
| Replay | 49 | 1.297 | 0 | 49 | 0 | 0 | 1448 | 418.45 |
| Shared | 49 | 1.297 | 0 | 49 | 0 | 0 | 1448 | 422.75 |
| Retry | 49 | 1.297 | 0 | 49 | 0 | 0 | 1448 | 451.78 |

Against the independent model, shared solved 0 additional cases and lost 50 solves. Retry gained 0 and lost 50. The two-sided paired sign probabilities for these differences were 1.78e-15 and 1.78e-15. These descriptive comparisons concern this particular seed and case generator, with no adjustment for multiple tests. Cases share task templates. They give no guarantee about new tasks or a new training seed.

## Training cost

| Policy | Episodes | Commands | Generated tokens | Zero-credit groups | Sampling and grading s | Learning s | Total train s |
|---|---:|---:|---:|---:|---:|---:|---:|
| Independent | 960 | 5017 | 47544 | 28 | 863.62 | 883.27 | 1747.16 |
| Replay | 960 | 4928 | 25957 | 55 | 541.25 | 51.26 | 592.56 |
| Shared | 960 | 3248 | 25957 | 55 | 553.74 | 58.10 | 611.90 |
| Retry | 1296 | 4442 | 35615 | 24 | 757.27 | 77.27 | 834.60 |

Each cell below gives cumulative seconds, cumulative commands and the mean grade for the most recent 20 groups used for learning. Training grades include stochastic decisions and differ from greedy held-out grades.

| Policy | Group 20 | Group 60 | Group 120 |
|---|---:|---:|---:|
| Independent | 268.4 / 833 / 1.227 | 763.8 / 2537 / 1.393 | 1747.2 / 5017 / 1.617 |
| Replay | 103.8 / 753 / 1.105 | 293.5 / 2448 / 1.411 | 592.6 / 4928 / 1.407 |
| Shared | 114.1 / 480 / 1.105 | 318.9 / 1608 / 1.411 | 611.9 / 3248 / 1.407 |
| Retry | 138.3 / 705 / 1.156 | 427.4 / 2312 / 1.365 | 834.6 / 4442 / 1.374 |

The replay and shared runs matched on every training transcript, all held-out actions and final adapter weights. Sharing saved 1680 calls (34.1%) while taking 19.34 more seconds. Replay reissues commands without rerunning the model on the prefix. These timings include CPU inference and cannot isolate the cost of a single restored state. Retry ran 42 replacement groups. 28 of them produced nonzero group-relative credit.

## Resource use

Each warm sample measures one of 119 full training updates after the first. The memory columns report maximum *sampled* physical footprint and RSS, in MiB, taken after each group for each process. These samples can miss transients. Shared pages can appear in both RSS readings. Swap-outs are system-wide over the entire process including evaluation.

| Policy | Warm p50 s | p95 s | p99 s | Trainer physical / RSS | Worker physical / RSS | Swap-outs |
|---|---:|---:|---:|---:|---:|---:|
| Independent | 13.25 | 26.43 | 32.96 | 3247.07 / 2671.38 | 968.77 / 631.31 | 611728 |
| Replay | 4.84 | 6.78 | 7.15 | 3161.35 / 3228.83 | 968.27 / 1106.33 | 47013 |
| Shared | 5.05 | 7.10 | 8.24 | 3083.96 / 2877.70 | 963.67 / 1044.53 | 0 |
| Retry | 6.35 | 12.87 | 16.04 | 2932.22 / 2776.23 | 972.30 / 1050.83 | 43409 |

Other applications were active on this Apple M3 Max. Early untrained and independent runs overlapped with local builds. The table uses separate repeats for both, with those builds stopped. Two unrelated rendering processes used about 4.7 CPU cores between them near update 83 of the independent repeat. Compare the exact actions and scores across those repeats. Timing is machine-specific and subject to contention. All traces, model digests and scores matched the original runs. Training time excludes setup, adapter export and evaluation. One process per mode and differences in system page activity limit conclusions about timing.
