# ChronoLab streaming state

The guest starts with a rolling pandas table, a paused generator and an open
SQLite transaction. It fits a scaler, a fraud classifier and a demand tree.
Each update replaces 500 of the 25,000 rows, updates merchant averages,
trains on the selected reports and records a forecast. Disputed labels are
noisy by construction. Dropping all the eligible rows leaves the scaler and
classifier intact. The demand forecast still uses the current inventory data.

## Prepare the private image

Follow [the CPython fixture instructions](../wlk/omni_bytes.md) on macOS
arm64. Keep the selected directory and generated caches private. Install
the local Python SDK and its test dependencies. Set `WASMER_TEST_FILES` to
the fixture repository and `WASMER_RL_WHEELS` to a private wheel cache.
From the Unified root, use the following commands.

```sh
images=vendor/wasmer-next/lib/sdk/rl-python/images
python3 "$images/wheels.py" chronolab "$WASMER_RL_WHEELS"
python3 "$images/prepare_bridge.py" chronolab
python3 -B -m pytest -p no:cacheprovider -q \
  "$images/test_chronolab_image.py" "$images/test_prepare_bridge.py"
```

The original bridge mount remains available. Preparation refuses to replace an
existing destination. The SDK installs the checked archives in a fresh guest.
The engine mounts their verified contents under `/wheels` and reuses locally
compiled extension artifacts. It must load the real package initializers.
The production WASIX linker metadata parser distinguishes absent optional
symbols from absent required symbols. The former have address zero. A missing
required function still fails the load.

## Verify recovery

```sh
cargo +nightly test --locked --release \
  --manifest-path benchmarks/omniworld/engine/Cargo.toml \
  --bin wasmer8-omniworld -- --ignored --exact chronolab::native_models --nocapture
python3 -B benchmarks/wlk/chrono_stream.py
```

The native test saves a fitted stream and checks two futures. It compares
the table columns, classifier, normalization statistics, tree structure,
random generator and ordered SQL records. The generator must also yield
the same next batch. SQL rollback only undoes the transaction. A full
rewind must reproduce the model and all other state as well. The
measurement compares reconstructing the seeded stream inside a loaded
interpreter with restoring it before an update. Neither timing includes
model inference by an external agent.

These checks cover the streaming component. They do not establish training
quality, resistance to reward manipulation or end-to-end agent throughput.

## Measured scope

On this 16-core M3 Max the complete guest loaded 179 native extensions.
The initial fidelity run took 2.08 ms to save the state. The two observed
restores took 1.57 ms and 1.64 ms. These observations exceed the design
targets of 90 µs and 40 µs respectively.

In the [continuation measurement](../../records/RL-12a/02-experiment-and-benchmark.json),
the median reset and training step took 101.08 ms when rebuilding and
67.77 ms when restoring. Both modes produced the same digest over 13
continuations. The first sample is separate. Twelve warm samples per
mode are insufficient to characterize rare delays. Loading all packages
took 15–18 seconds on this machine. Startup needs separate accounting.

## Settle orders inside a branch

`SettlementBook` creates accounts, inventory lots, orders, a journal and
incident deadlines. Pass `book.db` to `open_stream(seed, book.db)` to add
the model registry on the same connection. The `store`, `depot` and
`wholesale` layouts use different physical columns for units, prices and
invoice totals. Each order uses whole units and integer cents.

An incorrect invoice prevents the entire settlement statement from
completing. `book.reconcile()` repairs the open invoice and
`book.settle(turn)` posts the sale, reduces inventory, records its cost
and dates the incident. Each journal row names two distinct accounts and
one positive amount. A trigger updates both signed balances. An already
settled order is skipped. SQL rollback only reverses database changes.
Use a VM snapshot to restore the fitted model and its input stream too.

Run these checks from the repository root with the private fixtures prepared
above. The standalone ledger tests need Python with SQLite 3.37 or newer
and pytest. They do not import the numerical stack.

```sh
python3 -B -m pytest -p no:cacheprovider -q benchmarks/omniworld/test_chronolab_ledger.py
cargo +nightly test --release --locked \
  --manifest-path benchmarks/omniworld/engine/Cargo.toml \
  --bin wasmer8-omniworld -- --ignored --exact chronolab::native_settlements
python3 -B benchmarks/wlk/chrono_book.py
```

The guest uses the original pinned WASIX pandas 3.0.4 build. PyPI withdrew
the host 3.0.4 release after reports of datetime crashes. The supplemental
host check uses 3.0.6. This numeric workload exercises neither datetime
conversion nor parity between those two builds. Keep host and guest results
separate. Accounting here models a simulated store and supplies public
observations. A score must come from a separate verifier.

In the [order and model run](../../records/RL-12b/02-experiment-and-benchmark.json),
the first update and all twelve subsequent updates had matching state
digests. Median warm reconstruction and update took 109.61 ms, compared
with 43.87 ms to restore and update. The respective final process readings
were 464.17 and 418.69 MiB physical footprint, with RSS of 212.69 and
301.23 MiB. These are two separate processes. The metrics moved in
opposite directions. Cache state and compression were not controlled.
Do not infer a per-branch memory cost from these readings.
