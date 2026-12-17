# RL-28b · LiveCodeBench Execution v2 in a private Python guest

Read the checked Execution v2 Parquet split on the host, export only sample IDs, code and inputs, and grade literal output predictions inside a WASIX Python guest. The adapter covers the Execution v2 output prediction split. It excludes code generation, self-repair and other LiveCodeBench tasks. The workload alternates reference and blank predictions.

[Measured results](../../records/RL-28b/02-experiment-and-benchmark.json). Each of two processes matched every reference and blank verdict across 11 passes over all 479 samples.
