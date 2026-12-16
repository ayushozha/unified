# RT-15d · Measure Forge episode latency

Forge C and Rust reports include real per-episode timing distributions with observed counts. Only the first ordinary Rust evaluation contributes episode latencies.

[Measured results](../../records/RT-15d/02-experiment-and-benchmark.json). Seven runs of 16,384 real calls per version of the same runner produced the same guest result hash and checkpoint fields. The separate C pool verified one million calls.
