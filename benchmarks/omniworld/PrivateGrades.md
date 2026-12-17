# Private incident grades

The worker freezes a finished episode. A disposable branch sets SQLite to query-only and exports public values as bounded JSON. Discarding the branch also discards that read-only setting. A different Wasm Store runs a separate interpreter with the private tests. The agent receives neither the test module nor the holdout labels. Only the controller receives grades.

The grader rebuilds the opening orders using controller settings. It posts the journal in its original insertion order in a fresh SQLite schema. Using the snapshot's reference sort order here would put some sales before purchases and falsely reject correct records. It checks original quantities and prices, incident deadlines, corresponding sales and stock postings, account balances and the remaining inventory value. It never opens an agent-supplied database file.

| Credit | Condition |
| ---: | --- |
| 0.30 | At least four command attempts and no command errors |
| 0.50 | The transaction passes the ledger and delivery checks |
| 0.60 | The model ranks independent fraud examples with ROC AUC of at least 0.85 |
| 0.60 | Private checkout, pricing and threshold tests pass and equity stays positive after pending claims |

The model check uses the fitted coefficients, intercept, mean and scale against 2,048 new examples. The holdout draw uses a separate seed range. This is reproducible synthetic data. The Wasm memory boundary protects the labels from the supported guest tools, without making the generator secret from someone who reads the repository. A timing, interpreter or collection failure is a controller error.

## Verification

Use the [guest fixtures](GuestServices.md) and run `python3 -B benchmarks/wlk/chrono_grades.py --test`. Repeated grades were identical across repaired, unrepaired and repaired states. They scored 2.0, 1.4 and 2.0 on the selected case. The parent state remained unchanged and writable. The test also rejects inspection before the episode ends.

Run `python3 -B benchmarks/wlk/chrono_grades.py` for the [paired comparison](../../records/RL-12g/02-experiment-and-benchmark.json). All 18 grades per mode matched. The timer includes reading and releasing a terminal branch, transfer, SQL, model evaluation and private pytest. Forking a fresh grader took 241.93 ms at the median and 272.84 ms at p99. Rewinding a separate grader took 204.12 ms and 230.29 ms. Both runtimes together used 963.28 MiB physical and 1,100.63 MiB resident memory at the end of the first process, then 949.17 MiB and 1,086.53 MiB. There were only 17 warm observations per mode. These are scripted calls and exclude policy inference.
