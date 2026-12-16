# RL-23 · Recorded host tools in offline Python

RL-23 exercised 320 live host calls, then replayed the same results with zero calls to the provider. All 16 new tests and 91 previous SDK tests passed.

[Measured results](../../records/RL-23/02-experiment-and-benchmark.json). Across five guest commands, 320 live SHA-256 calls and 320 replayed results matched the independent digest. All recordings were byte-identical and replay made zero provider calls.
