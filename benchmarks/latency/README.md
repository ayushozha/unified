# Measuring rare delays

The benchmark runners use the Rust [HDR Histogram](https://docs.rs/hdrhistogram/latest/hdrhistogram/struct.Histogram.html) implementation already present in the runtime lockfile. Input values are unsigned nanoseconds. Record each completed operation once, before rounding. Build the histogram after the timed section. Never combine percentiles from different workers. Pool their raw observations first.

Each histogram has three significant digits. A reported value is the top of the selected bucket capped at the observed maximum. An estimate is `null` if the number of observations is too small to put even one sample in the requested tail. p99.9 needs at least 1,000 observations and p99.99 needs at least 10,000. Passing the threshold alone gives no statistical confidence guarantee. A single batch time cannot describe the latency of each job.

The Python WLK runners preserve their existing exact p50, p95 and p99 values. They add p99.9 and p99.99 from the same HDR library. The first call builds the locked Rust helper with nightly Cargo and caches its path for that Python process. Set `CARGO_TARGET_DIR` as for other benchmark tooling. On an offline host, first stage the dependencies in the Cargo cache.

From the repository root, run these checks with Python 3.9 or later.

```sh
cargo +nightly test --locked --release --manifest-path benchmarks/latency/Cargo.toml
(cd benchmarks/wlk && python3 -B -m unittest test_measure test_latency)
```

To measure postprocessing cost on macOS, install the release Wasmer RL wheel and run `python3 benchmarks/wlk/latency_cost.py`. It collects and verifies 20,000 guest transitions before timing either reporting method. The operation measured in the outer distribution is one complete report. The inner `turns_ns` distribution contains the actual guest samples.

## RL runs

Test 1 writes `task_latency_hdr` for each runner. It uses the task times measured in that run. The process sample remains 512 observations even when a separate batch estimate projects to 4,096. For Pyodide the old p99 field still selects the highest worker p99. Use the new histogram to see the pooled task distribution. The outer Node wall clock also includes transfer of the raw samples.

Test 3 reports idle calibration times separately. Test 5 reports one fork histogram per branch count. Each sample in that histogram measures a whole fork group. Very short copies can read as zero at the host clock resolution. Single total times, pass rates and data percentiles are not treated as latency samples.

Run `(cd benchmarks/rl-bench && python3 -B -m unittest test_task_latency)` and, with the SDK installed, `python3 benchmarks/wlk/latency_batches.py`. The second check verifies the pooling logic using eight successive groups of 512 guest steps.

## OmniWorld

The first stage and the CHK-02, CHK-03, CHK-04, CHK-21, ENG-06, ENG-08, ENG-15, ENG-16, ENG-17 and ENG-20 reports contain `latency_hdr`. Each key identifies a measured series. A suffix such as `_us` in the name describes the original timer. Values inside each histogram are nanoseconds, as marked by `unit`. Samples from different compiler modes, branch widths and stores are separate. Byte counts, training rewards and prior results do not enter a latency distribution.

Run `python3 benchmarks/wlk/omni_latency.py` on macOS with the OmniWorld CPython fixtures in place. It measures 10,000 snapshots of mutable globals, then replays the same observations through both report formats. The test validates the new estimates against the exact ranks. It checks that adding the histogram preserves the original percentiles. This comparison measures reporting cost only.

To inspect the end-to-end checkpoint output, prepare the repository's `fixtures/` directory and use a private output file.

```sh
cd benchmarks/omniworld/engine
cargo +nightly run --locked --release -- --chk02-bench "$(mktemp)"
```
