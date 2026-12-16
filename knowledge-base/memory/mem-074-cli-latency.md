# RT-15e · CLI latency reporting

The world command exposes observed counts and guarded tail estimates next to the legacy exact ranks. All runner families now use the same SDK histogram core. This does not claim speed gains or full cross-platform validation.

[Measured results](../../records/RT-15e/02-experiment-and-benchmark.json). All 140,000 verified CLI steps matched the expected result. Seventy percentile checks agreed with the exact ranks to within 0.1 percent. Tests at 999, 1,000, 9,999 and 10,000 verified the observation thresholds.
