# Live incident tools

A `chronolab_tools.Session` owns one application. Send one UTF-8 JSON string per request, up to 4,096 bytes including quotes and escaping. The examples show the decoded contents. The response is a JSON object with `ok`, `error`, `result`, the market `turn`, `equity_cents`, `done` and `submitted`.

| Command | Effect |
| --- | --- |
| `<sql>SELECT count(*) FROM orders WHERE settled IS NULL</sql>` | Read public data on the active SQLite transaction. |
| `<python>reconcile()</python>` | Repair inconsistent order totals using the current schema. |
| `<python>settle()</python>` | Attempt to settle orders and resolve incidents through the existing triggers. |
| `<python>mean('order_amount')</python>` | Read the real data frame's mean for a telemetry column. |
| `<python>read('/app/risk.py')</python>` | Read one current service file. |
| `<patch file="/app/risk.py">def allow(score, threshold): return score < threshold</patch>` | Validate and install a complete [service function](GuestServices.md) in the guest. |
| `<pytest/>` | Run the public checks. A successful invocation can report failed examples. |
| `<submit/>` | Finish the remaining market ticks with the current operating settings. |

All 12 [numeric actions](chronolab_env.py) are available as zero-argument Python calls. The parser accepts one supported call. SQL permits reads on the six public tables, selected aggregate and numeric functions, at most eight returned rows and a 20,000-instruction progress check. Each query restores the connection's previous size limits on exit.

A rejected command advances the market by one observation step. Submission can be the fourth call or later. An episode can also end at its horizon without submission. A later request is an error. An interpreter, test runner or storage failure propagates to the controller separately from an invalid action.

## Verification

Use the [guest service fixtures](GuestServices.md). Run `python3 -B benchmarks/wlk/chrono_tools.py --test` to fork a conversation, reject a query, rewind the branch and check the subsequent repair, public tests and submission. Run the same command without `--test` to compare the two transports.

Nine eight-turn transcripts matched on every public response and final application state. The text wrapper took 21.72 ms at the median and 24.72 ms at p99. Direct byte calls took 21.48 ms and 25.14 ms. Physical footprint and RSS were 474.78 and 547.27 MiB, then 474.36 and 546.84 MiB. Only 71 warm samples were available per process. The [measurement](../../records/RL-12f/02-experiment-and-benchmark.json) excludes private evaluation, policy generation and pytest.
