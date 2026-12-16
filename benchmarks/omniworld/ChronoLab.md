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

## Reusing a worker after dropping a model

Some extension functions refer to exports of their own module. A strong
reference from the callback to those exports kept 180 extra instances and
48,151 table elements alive after dropping one branch. The loader now lets
the world own each binding. A callback borrows a live binding for one call.

With the wheel mount above, run the following from the repository root.

```sh
cargo +nightly test --release --locked \
  --manifest-path benchmarks/omniworld/engine/Cargo.toml \
  --bin wasmer8-omniworld -- --exact py_vm::reclaim::recycle --ignored --nocapture
python3 -B benchmarks/wlk/chrono_reclaim.py
```

Each of five successive fork, update and release cycles returned all nine
live object counts and the table charge to the original parent. The store
recycled 48,832 objects per child. Slot capacity stopped growing after the
first child. Dropping the parent left zero instances, memories, tables
and charged table elements. Initial fingerprinting resolves 13 more
functions on this image, so the test fingerprints the parent before
recording its starting counts.

The [reuse measurement](../../records/ENG-16a/02-experiment-and-benchmark.json)
times one integer global allocation, read and release in a worker that
just retired a model. The control keeps the previous references alive
explicitly. Each process checks all 257 values and the next model update.
The 256 warm samples exclude guest startup and the initial cleanup.

| Ownership after dropping a child | Median import | p99 import | Physical footprint | RSS |
| --- | ---: | ---: | ---: | ---: |
| References retained by the control | 8.987 ms | 19.968 ms | 509.78 MiB | 389.09 MiB |
| References released at drop | 125 ns | 209 ns | 483.25 MiB | 373.22 MiB |

The small result measures a host allocation in isolation and is sensitive
to timer resolution. Complete child cleanup still took 24.87–29.11 ms.
The separate processes can experience different cache and compression
conditions. Use their live object counts to check reclamation.

## Numeric actions

`ChronoLab(seed, horizon=100)` returns one stateful environment.
`observe()` returns 32 finite floating point values for operating balances,
inventory, incidents, time, telemetry quantiles, classifier state and demand.
`step(action)` returns the next observation, change in equity in currency
units, termination and truncation flags, and a record of the action.
The record includes the integer equity in cents, the turn number and
whether the requested operation could be applied.

The twelve actions in `chronolab_env.ACTIONS` cover observation,
reconciliation, settlement, filtering, accepting all reports, retraining,
hedging, borrowing, repayment, restocking and two risk thresholds.
The stream advances even when a valid request cannot be applied.
Malformed actions leave the turn unchanged. Lost equity ends an episode.
Reaching its horizon truncates it. Both prevent further operations.

The classifier decides which arrivals to accept. Chargebacks reach cash
four turns later but reduce equity as soon as they are due. Borrowed
money raises both cash and debt. The observation and reward are public
operating data and must stay separate from independent task grading.

`step_bytes` takes one action byte and returns a little-endian
`<BBqd32f` record of 146 bytes. The first byte uses bits 0, 1 and 2
for termination, truncation and action applied. The next fields contain
the turn, equity in cents, reward and observation.

```sh
cargo +nightly test --release --locked \
  --manifest-path benchmarks/omniworld/engine/Cargo.toml \
  --bin wasmer8-omniworld -- --exact chronolab::actions::active_trajectory --ignored
python3 -B benchmarks/wlk/chrono_actions.py
```

In the [native comparison](../../records/RL-12c/02-experiment-and-benchmark.json),
four pairs of processes each ran two rounds of all twelve actions,
alternating which transport went first. The 192 measured transitions
agreed across both paths, including final model and accounting state.

| Transport | Warm median | p95 | p99 | Active turns/s | Median footprint / RSS |
| --- | ---: | ---: | ---: | ---: | ---: |
| Text and JSON | 21.73 ms | 96.81 ms | 188.00 ms | 30.09 | 462.06 / 315.20 MiB |
| Byte record | 34.81 ms | 57.93 ms | 86.92 ms | 25.85 | 462.44 / 506.64 MiB |

Each path contains 92 warm whole guest actions, including the 500-row
update and observation. The p99 is the maximum in this sample. The byte
path had a higher median and lower p95. The host compressed pages during
seven of the eight processes. It reported zero swap-outs during the
measurement windows. Background load varied enough to reverse the median
ordering in one of four pairs. These data do not establish a preferred
transport or a latency bound. Training and external policy inference
are outside the timers.
