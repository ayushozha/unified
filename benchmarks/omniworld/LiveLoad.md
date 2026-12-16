# Measure live Python and SQLite workloads

Run these checks on macOS arm64 with the pinned unmodified CPython fixture
from [the setup guide](../wlk/omni_bytes.md). Set `UNIFIED_OMNI_FIXTURES`
to the private fixture directory. Run one suite at a time from the repo root.

```sh
cargo +nightly test --locked --release \
  --manifest-path benchmarks/omniworld/engine/Cargo.toml \
  --bin wasmer8-omniworld -- --exact live_load::tests::active_horizon --ignored --nocapture
python3 -B benchmarks/wlk/live_density.py
```

## What counts as a turn

Once a company goes bankrupt, the environment accepts calls but stops updating
its ledger. With seed 77777 the old cycle terminates at turn 23. The remaining
977 calls count as no further progress. Retire the historical 37.53 ms figure
and the throughput derived from it. Raw historical results remain unchanged.

Stage 1 and CHK-02 now repair vulnerabilities, renew hedges and adjust purchases
or service from the current observation. Each step must advance the guest clock
by one turn. Every sampled checkpoint must have an open SQL transaction. A
rewind to the same starting snapshot must reproduce the same five state
fingerprints. Elapsed time includes those five checks. The distribution in
`active_turn_ns` times action selection and execution. It excludes fingerprinting.

## Interpreting density

The load test runs 4,096 independent copies of a single initialized company
through three rounds. It runs three fresh processes for each of five worker
counts, varying the order between repeats.
Eight action sequences repeat evenly across slots. Each of the 12,288 measured
transitions must equal the corresponding serial reference in every returned
field. After timing, the test reopens every slot, checks its final fingerprint
and verifies that its database transaction is open. Failure aborts the run.

- **Standby** holds all immutable starting snapshots and a separate memory map
  and kernel state per slot. Guest code and clean pages can be shared.
- **Active** samples after each round while every modified world is retained.
  A worker runs one world at a time. 4,096 resident worlds do not imply 4,096
  simultaneous CPU executions.
- **Memory** pairs report physical footprint and RSS in bytes. The incremental
  per-world cost subtracts the warmed process baseline and includes measurement
  buffers. The released sample includes retained process allocations. Compressor
  and swap changes describe the whole machine. They cannot identify one process.
- **Latency** includes restoring, running one real turn and retaining the updated
  snapshot. It excludes queue wait. Component percentiles cannot be added.
  The throughput denominator uses elapsed round time across all workers and
  includes synchronization. CPU seconds include initialization and verification.
  No single short run establishes a sustained service guarantee.

## Local results on December 16, 2026

On a 16-core Apple M3 Max with 64 GiB of memory, 8 workers delivered 94% of
the 16-worker throughput with 69% lower p99 turn latency and 23% less physical
memory. The two-worker configuration kept p99 below 2 ms in each of three
trials. There were no mismatches in 184,320 transitions and 61,440 final states.

| Workers | Turns/s | p50 ms | p95 ms | p99 ms | p99.9 ms | p99.99 ms | Physical MiB | RSS MiB |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 1,104 | 0.84 | 1.30 | 1.82 | 3.82 | 12.65 | 212.5 | 231.2 |
| 2 | 2,112 | 0.87 | 1.36 | 1.88 | 3.42 | 6.49 | 224.2 | 244.5 |
| 4 | 2,301 | 1.25 | 3.17 | 5.62 | 23.54 | 48.99 | 246.5 | 241.1 |
| 8 | 4,111 | 1.71 | 3.03 | 4.90 | 9.60 | 13.33 | 297.7 | 317.8 |
| 16 | 4,368 | 2.75 | 7.56 | 15.58 | 29.05 | 42.21 | 385.2 | 405.0 |

Each column gives the median of three per-process measurements. Each process
supplied 12,288 observations, so the p99.99 estimate is sensitive to a few
delays. The machine ran other applications. Ten trials saw system-wide page
compression. In one four-worker trial RSS fell below the warm baseline during
the workload. Keep the signed change and use the total physical footprint
when comparing configurations. See the [raw worker sweep](../../records/INF-09a/02-experiment-and-benchmark.json)
for the individual samples. The two detailed profiles are the first one-worker
and sixteen-worker trials.

The separate single-world test completed 1,000 actual turns in 322 ms and
verified five matching checkpoints on replay. The full CHK-02 test took
521 ms for those 1,000 turns. Both runs used the same seed and workload.
The latter measured a median restore of 74.29 µs and a p99 of 163.83 µs.
It missed the 40 µs design goal on this host. These times exclude any external
model inference or network calls.

## Separate repeat under memory pressure

A follow-up on the same Mac used the same three action offsets, now
expressed as a shared constant. It kept eight workers and increased the
number of worlds. Both runs passed. The 4,096-world run retained the
original digest. Latency deteriorated during heavy system compression.

| Worlds | Verified turns | Turns/s | p50 ms | p99 ms | p99.99 ms | Physical MiB | RSS MiB | System page compressions |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 4,096 | 12,288 | 1,210 | 3.44 | 62.16 | 185.20 | 288.6 | 159.3 | 2,375,039 |
| 8,192 | 24,576 | 940 | 3.19 | 101.78 | 372.77 | 390.4 | 197.0 | 4,923,598 |

The second run saw 170,512 system-wide page swap-outs. The contribution
of any one process is unknown. Do not extrapolate the number of worlds
that can meet a latency goal from per-world memory alone.

To repeat the pair, run from `benchmarks/wlk` with the same fixture setup.

```sh
python3 -B - <<'PY'
from live_density import binary, trial
exe = binary()
for worlds in (4096, 8192):
    print(trial(exe, 8, worlds))
PY
```
