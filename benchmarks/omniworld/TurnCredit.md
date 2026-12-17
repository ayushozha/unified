# Estimate the value of a single model command

Follow [the tree training setup](LiveTree.md). Run these commands from the checkout root with the same local worker and CPU weights.

```sh
python3 -B -m pytest -q benchmarks/omniworld/test_turn_credit.py
python3 -B benchmarks/wlk/turn_credit.py
```

At a shared guest state, sample eight independent continuations and obtain their terminal grades. Calling `Learner.train_turn(lanes)` takes the mean of the grades for each distinct first command. Every occurrence of that command gets the same estimated value. More frequent commands retain their sampled frequency. The learner normalizes those eight estimates, then updates only the actual token choices of the first command. Future commands affect terminal returns but get no gradient at this branch.

The estimator checks prefix identity in memory and the common first decision context. It rejects incomplete or unrelated branches. If all estimated values are equal, the group gives no relative learning signal even when later outcomes vary.

## Four independent update pairs

The [paired experiment](../../records/RL-22/02-experiment-and-benchmark.json) reset the adapter and optimizer for each case. Each path ran 110 public commands. The 32 episode transcripts and terminal grades were identical. Changing credit assignment changes the optimization objective, so learned parameters may differ.

| Metric | Whole continuation | First independent command |
|---|---:|---:|
| Token decisions credited | 204 | 46 |
| Rollouts and private grades | 19.50 s | 19.68 s |
| Four optimizer updates | 18.57 s | 2.10 s |
| Total excluding startup and resets | 38.07 s | 21.78 s |
| Warm group p50 | 10.56 s | 5.60 s |
| Warm group p95 and p99 | 11.96 s | 6.05 s |
| Final trainer physical footprint / RSS | 3395.64 / 3463.11 MiB | 2852.00 / 2919.28 MiB |
| Final worker physical footprint / RSS | 917.88 / 1055.94 MiB | 919.86 / 1057.92 MiB |

Only three groups were warm in each process. The upper percentiles equal the maximum. System-wide page compressions were 40262 and 0 with 0 and 0 swapouts. Reclamation can affect the final footprint. Independent single-step updates measure execution cost, with no conclusion about long-term learning.
