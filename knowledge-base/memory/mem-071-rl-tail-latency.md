# RT-15b · Pool RL latency observations

RL batch histograms pool raw observations. Idle calibration and fork reports keep each workload separate. The new report uses all individual task times and leaves existing aggregate fields available.

[Measured results](../../records/RT-15b/02-experiment-and-benchmark.json). All 4,096 real guest steps produced the expected values. Eleven paired reports matched on historical fields. The p99.9 estimate matched the exact 39,167 ns rank and p99.99 remained unavailable.
