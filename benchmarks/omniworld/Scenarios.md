# ChronoLab scenarios

The trusted controller calls `scenario(split, index)` in
[chronolab_scenarios.py](chronolab_scenarios.py). It sends only
`case.settings()` to the numeric guest. The task tier, service fault
selection and template stay outside the interpreter. An agent can observe
public application data. The case generator carries no private grading
rules or held-out labels.

| Split | Cases | Per tier | Physical order schema | Active turns | Turns in each episode |
| --- | ---: | ---: | --- | ---: | --- |
| Training | 240 | 60 | 240 store | 1,256 | 4 to 6 |
| Evaluation | 200 | 50 | 100 depot and 100 wholesale | 1,448 | 6 to 8 |

The four tiers cover invoices, disputed reports, service failures and
compound incidents. Half of each split has a service fault selected.
The numeric test measures the actual episode settings. It does not load
the broken service or score its repair.

Training uses the retail template. Evaluation reserves returns and
freight, including different physical names for quantity, rate and total.
Within each tier, every evaluation episode is longer than its training
counterpart. Training disruptions begin on turn one or two and evaluation
disruptions on turn three or four. For the two disputed-report tiers,
the training rate is 55–80% and the evaluation rate is 85–96%.
Supplier shifts range from 250 to 900 parts per million during training
and from 1,100 to 1,900 in evaluation. The high bit of the estimator seed
separates the two sets. Every fraud case runs for at least four turns
after the disruption, allowing the first delayed claims to reach cash.

The opening batch in a numeric episode now uses clean labels, so a
scheduled disruption cannot contaminate the initial fit. Standalone
`open_stream(seed)` keeps its original initial behavior.

## Verify

After preparing the [ChronoLab guest](ChronoLab.md), run this from
the repository root.

```sh
python3 -B benchmarks/wlk/chrono_scenarios.py
```

The runner uses a fixed public action order. It closes and recreates
the live database and fitted objects in a loaded interpreter. A second
process restores the interpreter to the post-import state before each
new episode. Both execute every case in the same order. Each digest
covers the full transition history, physical order columns, ledger,
pending claims, rolling frame, fitted models and paused stream. No
learning or tuning takes place on the evaluation cases.

## Complete episode measurements

The [two guest processes](../../records/RL-12d/02-experiment-and-benchmark.json)
matched all 440 distinct outcomes, covering 5,408 active turns in total.
The 439 warm episodes per process mix four different workloads and four
to eight turns. Timing includes setup of each individual world, all
actions, digest computation and closing the database.

| Reset policy | p50 | p95 | p99 | Episodes/s | Final footprint / RSS |
| --- | ---: | ---: | ---: | ---: | ---: |
| Recreate episode objects | 199.51 ms | 324.87 ms | 496.25 ms | 4.71 | 462.20 / 123.77 MiB |
| Restore interpreter, then recreate episode | 380.97 ms | 802.18 ms | 1,015.83 ms | 2.39 | 413.45 / 123.11 MiB |

The second process reset the interpreter and still built a fresh fitted
model on every case. The [model continuation](ChronoLab.md) restores a
model that has already been fitted. Its timings answer a different
question. System compression and swapping occurred while the scenarios
ran. The two processes ran once each in a fixed order. The timing
difference cannot be attributed to a single cause or used to predict
the cost of a single memory rewind.
