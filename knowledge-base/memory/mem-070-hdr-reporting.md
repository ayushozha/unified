# RT-15a · Shared HDR latency reporting

WLK reports HDR p99.9 and p99.99 in nanoseconds when enough observations are available. The reporting work is outside the timed guest loop.

[Measured results](../../records/RT-15a/02-experiment-and-benchmark.json). Each of 20,000 actual turns returned its expected observation and reward. Both tail estimates were within 0.1 percent of the exact ranks. Eleven prior and current summaries matched on the existing metrics.
