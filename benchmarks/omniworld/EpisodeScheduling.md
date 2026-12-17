# Run uneven Python episodes across workers

The policy evaluator places a finite set of seed indices in thread-local queues. Each worker owns its interpreter, store and live episode until completion. An idle worker can take an unstarted seed index from a peer. No thread hands a running guest to another thread. The evaluator orders results by input index and keeps the previous summation groups so that minor changes in floating-point reduction order cannot alter a score.

## Reproduce

Prepare the [stock Python fixtures](../wlk/omni_bytes.md) and set `UNIFIED_OMNI_FIXTURES`. From the repository root, run the commands below.

```sh
cargo +nightly test --locked --release --manifest-path benchmarks/omniworld/engine/Cargo.toml \
  --bin wasmer8-omniworld -- --exact episodes::tests::workload::serial_and_parallel_match --ignored
python3 -B benchmarks/wlk/episode_scheduling.py
```

The [comparison](../../records/PAR-06/02-experiment-and-benchmark.json) starts eight threads with 16 assigned episodes each. All 128 arrive at once. Uniform episodes have a horizon of 40 turns. The mixed set starts with 32 episodes of 60 turns and ends with 96 of six turns. Every result includes reward, equity and survival. Each assignment must produce the same ordered SHA-256 for a given workload.

| Workload | Assignment | Reassigned | Episodes/s | Queue ms | Service ms | Total ms | Physical / RSS MiB |
|---|---|---:|---:|---:|---:|---:|---:|
| Uniform | Fixed | 0 | 130.82 | 401.31 / 1085.82 | 48.54 / 191.24 | 463.30 / 1134.07 | 197.40 / 217.82 |
| Uniform | Stealing | 17 | 141.41 | 394.98 / 1036.88 | 45.92 / 199.76 | 464.47 / 1083.78 | 196.74 / 217.19 |
| Mixed | Fixed | 0 | 164.93 | 213.60 / 740.89 | 27.60 / 92.66 | 245.71 / 759.87 | 195.71 / 216.10 |
| Mixed | Stealing | 39 | 197.98 | 184.32 / 491.96 | 26.34 / 156.19 | 214.89 / 575.62 | 199.59 / 220.02 |

Each row covers two fresh runs. Reassigned counts unstarted jobs taken from peers. Time columns give p50 / p99 over 256 episodes. Queue time includes worker setup and earlier requests. Service includes booting the world and executing the policy. Total time starts at common release. Do not add component percentiles. Throughput includes joining the workers and ordering results. Memory gives the median of each run's highest reading from eight checkpoints. Peaks between samples and system-wide memory pressure can change the observed values. These finite bursts do not measure sustained arrivals.
