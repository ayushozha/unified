# RT-06 · Carry a monotonic deadline through worker admission

A timed world can now honor an earlier monotonic cutoff supplied before queueing. Expired requests cannot publish late state. Median call latency was 6.58 microseconds for the fixed ceiling and 6.42 with varying cutoffs. The p99.99 estimate rose from 64.22 to 96.06 microseconds.

[Measured results](../../records/RT-06/02-experiment-and-benchmark.json). Six sequential processes checked 60,006 real updates to guest memory and a hidden global. Each stream matched the independent expected digest. Shortening and trying to extend a deadline both interrupted a looping guest without publishing writes.
