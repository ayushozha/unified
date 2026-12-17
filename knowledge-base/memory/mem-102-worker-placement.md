# RT-04 · Verify requested placement on persistent execution workers

The SDK can set and verify the CPU mask of each Linux worker and request a scheduling class on macOS. CPU binding does not reserve exclusivity. macOS quality of service is a scheduling request only.

[Measured results](../../records/RT-04/02-experiment-and-benchmark.json). All four runs matched the independently computed ordering and digest over 5,001 batches of 64 lanes per process. Each explicit request had to pass worker-side verification.
