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

## Forge

The Rust reports measure guest calls during the first ordinary evaluation, excluding training rounds and held-out evaluations. The C report measures each guest call during pooled evaluation. Each worker writes to private, preallocated storage. Timing adds two clock reads per call and eight bytes of raw storage per episode. The aggregate wall time includes those clock reads. The histograms are built after all workers join. The compilation and sweep distributions count whole compiles and fleet sweeps respectively.

The Rust v8 manifest uses this repository's engine. The v7 manifest still expects its existing local 7.5.0 checkout. The Rust binaries use the linked types crate for their version label. Historical reports were left intact. To reproduce the instrumentation comparison on macOS, start in the repository root. Use the same v8 manifest, vendored engine and guest for both binaries. The older source prints alpha.2 regardless of the linked version.

```sh
stage=$(mktemp -d)
export CARGO_TARGET_DIR="$stage/target"
export FORGE_BEFORE="$stage/before" FORGE_AFTER="$stage/after"
old=8f50f0b10d06f63dad21a27722a90013391bef80
forge=benchmarks/forge-1m
mkdir -p "$stage/$forge/runner-v8/src" "$stage/$forge/src_shared"
ln -s "$PWD/vendor" "$stage/vendor"
ln -s "$PWD/benchmarks/latency" "$stage/benchmarks/latency"
cp "$forge/runner-v8/Cargo.toml" "$forge/runner-v8/Cargo.lock" "$stage/$forge/runner-v8/"
for src in runner-v8/src/main.rs src_shared/forge_runner.rs
do
    git show "$old:$forge/$src" > "$stage/$forge/$src"
done
cargo +nightly build --locked --release --manifest-path "$stage/$forge/runner-v8/Cargo.toml"
cp "$CARGO_TARGET_DIR/release/forge-runner-v8" "$FORGE_BEFORE"
for src in runner-v8/src/main.rs src_shared/forge_runner.rs
do
    cp "$forge/$src" "$stage/$forge/$src"
done
cargo +nightly build --locked --release --manifest-path "$stage/$forge/runner-v8/Cargo.toml"
cp "$CARGO_TARGET_DIR/release/forge-runner-v8" "$FORGE_AFTER"
python3 benchmarks/wlk/forge_latency.py
```

The C runner now links the same Rust histogram library. Build from source because the historical executables predate this field. Set `WASMER_INC` to the directory with the matching Wasmer headers and `WASMER_LIB` to the directory with its dynamic library.

```sh
export CARGO_TARGET_DIR=$(mktemp -d)
cargo +nightly build --locked --release --lib --manifest-path benchmarks/latency/Cargo.toml
cd benchmarks/forge-1m
hdr="$CARGO_TARGET_DIR/release/libbenchmark_latency.a"
clang -Wall -Wextra -Werror test_latency.c "$hdr" -o "$CARGO_TARGET_DIR/check"
"$CARGO_TARGET_DIR/check"
clang -O3 -Iguest -I"$WASMER_INC" capi_bench.c "$hdr" -L"$WASMER_LIB" -Wl,-rpath,"$WASMER_LIB" -lwasmer -o "$CARGO_TARGET_DIR/forge-c"
"$CARGO_TARGET_DIR/forge-c" guest/forge_arm.wasm
```

## Native world command

`wasmer world bench` includes a `latency_hdr` object with the number of verified steps and estimates in nanoseconds. It covers both restoring the checkpoint and executing the chosen action. The old `rewind_step_ns` values remain exact order statistics for existing clients. Those legacy fields can equal the maximum for small runs. Use `latency_hdr` to distinguish a measured tail from an insufficient sample. The histogram and sorting run after the throughput timer stops.

The computation is in the private `wasmer-latency` SDK crate. The standalone JSON and C entry points link that crate. Run the following from the repository root with Rust nightly on macOS.

```sh
(cd vendor/wasmer-next && cargo +nightly test --locked -p wasmer-latency)
(cd vendor/wasmer-next && cargo +nightly test --locked -p wasmer-cli --test world)
python3 benchmarks/wlk/world_latency.py
```

The last check runs the debug CLI seven times from a seed and seven times from a serialized checkpoint. Each run verifies the same 10,000 rewind-and-step operations. It compares each estimate with its exact order statistic and checks the returned observation, reward, flags and step number.
