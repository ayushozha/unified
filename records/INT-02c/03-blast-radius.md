# INT-02c · Reduce records returned by scoped callbacks

Read selected integer fields from complete JSON responses and evaluate the reduction in bounded Wasm calls. Keep the most recent arrays and globals available.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | Bound field count, block width and JSON response size. Copy responses before the caller can mutate them. Physical and RSS counters cover the driver only. Final physical footprint and RSS were 30,990,888 and 44,539,904 bytes, then 22,733,472 and 45,727,744 bytes. |
| Determinism and branch isolation | Isolation | Keep only immutable compiled code in the shared pool. Feed state and grants are private to a checkout. Verify later transfer to the WASIX guest. |
| Security and escape surface | Security | Never insert field names into Wasm text. Accept only integers, guard expressions and stop at the first invalid reply or trap. Do not retry effects. |
| Cross platform parity | Platform | Tested on ARM64 macOS with Python 3.12 for the local suite and 3.14 for the upstream comparison. |
| Compiler tier compatibility | Compiler | Group up to 62 scalar inputs per call. Pass the exact count and skip inactive rows. Preserve order for noncommutative operations. |
| Api and abi stability | Compatibility | No change to the original API. Compiled sessions cannot recover a wider Python result after an external effect, so they fail closed. |
| Hot path latency impact | Latency | All responses contain 100 dictionaries with five fields. Time one checkout, 20 calls and complete release. The first run includes compilation and the candidate was slightly slower there. Warm p50 / p95 / p99 were 4,469,500 / 5,783,584 / 13,276,500 ns, then 3,066,208 / 3,387,625 / 3,542,792 ns. Throughput was 209.2 and 334.95 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- The isolated SDK copy completed the full local suite. 223 passed, 11 skipped.
- Ruff passed.
- Formatting passed.
- Result equality, latency, throughput and host process memory were recorded in the experiment.
- Optional integration suite in its local environment. FastMCP 3.4.16 requires Monty 0.0.17 and failed when initially paired with 1.7.0. Its pinned pair passed.
- Optional integration suite in its local environment. Tests passed.
- Optional integration suite in its local environment. Tests passed.
- Optional integration suite in its local environment. Tests passed.
- Optional integration suite in its local environment. Tests passed.
- Optional integration suite in its local environment. Tests passed.

This driver runs the original loop through Python. The upstream Rust driver and the other Monty interpreter cases are separate tests.
