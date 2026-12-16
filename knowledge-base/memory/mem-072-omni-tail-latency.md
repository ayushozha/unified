# RT-15c · Native OmniWorld tail latency

Native reports normalize host timing vectors to nanoseconds and keep each workload separate. Report historical percentiles and the new distributions independently.

[Measured results](../../records/RT-15c/02-experiment-and-benchmark.json). One unmodified CPython image generated 10,000 snapshot measurements. Both estimates stayed within 0.1 percent of the exact ranks across 51 replays. The CHK-02 binary also produced the three expected sample counts.
