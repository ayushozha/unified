# Train on a full incident group

Follow the [CPU model setup](LanguagePolicy.md) and the [worker instructions](IncidentWorker.md). With the offline weights and verified guest fixtures, run these commands from the root.

```sh
python3 -B -m pytest -q benchmarks/omniworld/test_incident_grpo.py
python3 -B benchmarks/wlk/group_training.py
```

Each group starts at one clean opening. Eight model trajectories start before the first command. They inspect a live database, operate the business and can patch a service, run checks or submit. A command can fail and still cost a turn. The guest processes each lane separately, including its own private terminal grade. The policy receives the installed expressions, public schema and the results of past tools. Its grammar limits command syntax and schedules the SQL inspection first. No script selects a correct repair.

The optimizer uses group-relative policy optimization (GRPO). It centers the eight grades, divides by their sample standard deviation plus 0.0001 and assigns zero credit if all grades match. Each trajectory gets equal weight. The learner averages over actual token choices within each trajectory and excludes forced tokens. Its clipped ratio uses a 0.2 radius. The KL penalty measures the exact change in token distribution from the frozen model over the legal vocabulary, with weight 0.04. Gradients are clipped at norm one.

The CPU optimizer takes one on-policy AdamW step per group with a cosine schedule starting at 0.00005. Sampling temperature is 1.6. At this update cadence the importance ratio starts near one. Tests check clipping separately with changed probabilities of both signs. The end-to-end run checks each recorded log probability before applying a step.

## Four training cases on Apple M3 Max

The [paired evidence](../../records/RL-12j/02-experiment-and-benchmark.json) covers one group per difficulty tier. Both learners ran 145 commands and optimized 238 decisions each. All 32 episode pairs matched on command tokens, replies and private grades. Each process hashed frozen parameters before and after, and verified that the adapter changed.

| Metric | Serial model calls | Grouped model calls |
|---|---:|---:|
| Startup | 19.34 s | 17.94 s |
| Sampling, execution and grading | 30.47 s | 19.32 s |
| Four learning steps | 21.33 s | 21.48 s |
| All 32 episodes with learning, excluding startup | 51.80 s | 40.79 s |
| Episodes/s with learning | 0.618 | 0.784 |
| Warm group p50 | 10.72 s | 8.79 s |
| Warm group p95 and p99 | 16.49 s | 12.74 s |
| Final trainer physical footprint / RSS | 3438.32 / 3506.08 MiB | 3418.43 / 3486.09 MiB |
| Final worker physical footprint / RSS | 920.41 / 1058.47 MiB | 917.27 / 1055.36 MiB |

Only three groups were warm per run. The upper percentiles are the maximum. There were 145942 and 68209 system-wide page compressions and 0 and 0 swapouts. Other processes and page reclamation affect these measures. Process readings are separate because adding RSS can double-count shared pages.

There were 2 perfect grades out of 32 training trajectories per mode. These four updates verify integration. They cannot establish convergence or performance on unseen tasks.
