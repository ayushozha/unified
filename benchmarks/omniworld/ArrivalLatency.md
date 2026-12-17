# How long a Python request waits under load

Use the [same verified fixtures and Rust setup](LiveLoad.md) as the worker sweep. Run `python3 -Bu benchmarks/wlk/arrival_latency.py` from the checkout root. This test changes the clock used to measure a request. Each request has a scheduled arrival, regardless of how long the previous one took.

A single launch holds 4,096 live Python and SQLite worlds on eight workers. Precompute the offset of request *i* as the integer part of *i* × 1,000,000,000 / offered rate in nanoseconds. Interleave workers and keep each world on its owner. The three turns per world form one continuous stream with no barrier between rounds. Sleep until due, or run immediately when behind. Keep scheduling when delays accumulate. The test drains every request and records total elapsed time through the last completion. A late wake-up counts as waiting.

Each turn restores the current state, executes an active action and saves the next snapshot. Compare every returned field against a serial reference. After the final memory sample, restore every slot once more, verify the open transaction and hash the ordered fingerprints. The [18 measured processes](../../records/RT-02a/02-experiment-and-benchmark.json) cover 221,184 active turns and 73,728 final-state checks. Results exclude model generation, RPC, boot, slot creation and final verification. Service measurements begin when the worker starts. Response time begins at the scheduled arrival.

## Latency on Apple M3 Max

Rates are measured in turns per second and latency in milliseconds. Each cell is the median of three per-process values. The five central latency columns describe the complete response. Queue and service percentiles come from different distributions and cannot be added.

| Offered | Completed | p50 | p95 | p99 | p99.9 | p99.99 | Wait p99 | Service p99 |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 500 | 500 | 4.69 | 8.50 | 10.50 | 25.77 | 37.45 | 7.51 | 5.60 |
| 1000 | 1000 | 2.95 | 4.75 | 7.96 | 37.49 | 46.01 | 3.58 | 5.10 |
| 2000 | 1998 | 2.56 | 57.54 | 90.18 | 110.62 | 115.54 | 86.18 | 8.29 |
| 3000 | 2527 | 162.66 | 638.06 | 750.26 | 795.34 | 795.87 | 746.59 | 8.00 |
| 4000 | 3469 | 214.04 | 468.19 | 477.89 | 506.20 | 510.31 | 475.79 | 7.91 |
| 5000 | 3938 | 276.30 | 619.18 | 654.31 | 662.18 | 664.23 | 652.21 | 3.37 |

## Late responses

Counts are over all 36,864 arrivals per offered rate. Compare unrounded latency with each threshold. These are diagnostic thresholds. No timeouts or rejections are applied.

| Offered | >2 ms | >5 ms | >10 ms | >20 ms | >100 ms | Response p99 per run, ms |
|---:|---:|---:|---:|---:|---:|---:|
| 500 | 30348 | 16965 | 523 | 65 | 0 | 11.27 / 9.88 / 10.50 |
| 1000 | 26211 | 1684 | 404 | 183 | 0 | 5.68 / 21.27 / 7.96 |
| 2000 | 26961 | 7648 | 5602 | 4168 | 693 | 90.18 / 50.66 / 176.82 |
| 3000 | 25047 | 23379 | 22871 | 22280 | 17304 | 750.26 / 821.56 / 167.77 |
| 4000 | 31390 | 30204 | 28169 | 26729 | 23125 | 682.10 / 477.89 / 476.58 |
| 5000 | 33495 | 31982 | 31066 | 29693 | 20822 | 1837.11 / 68.29 / 654.31 |

## Resource use

| Offered | Physical MiB | RSS MiB | User CPU s | System CPU s | System swap-outs per run |
|---:|---:|---:|---:|---:|---:|
| 500 | 274.39 | 141.16 | 6.64 | 19.32 | 219892 / 1444 / 26072 |
| 1000 | 279.77 | 247.34 | 5.42 | 17.81 | 0 / 0 / 0 |
| 2000 | 276.52 | 207.86 | 7.32 | 26.62 | 34620 / 0 / 14352 |
| 3000 | 295.75 | 238.97 | 7.94 | 31.06 | 19252 / 0 / 0 |
| 4000 | 294.80 | 269.66 | 6.70 | 22.80 | 0 / 0 / 0 |
| 5000 | 295.61 | 298.67 | 7.22 | 23.70 | 0 / 0 / 0 |

Take memory with all final worlds retained. CPU seconds include initialization, verification and teardown. The first four columns after offered load show medians. System pressure includes unrelated programs. Each histogram has 12,288 requests. Rare delays can change its p99.99 materially. This finite stream measures response to a constant arrival rate on a single host. Sustained capacity and a 24-hour tail objective remain unverified.
