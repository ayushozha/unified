# PAR-09b · Apply a shared limit before staging branches

A pool can reserve every lane at once against a shared limit. Capacity and memory refusals happen before a fork or budget charge. On macOS the policy uses the larger of resident and physical bytes to account for compression.

[Measured results](../../records/PAR-09b/02-experiment-and-benchmark.json). Six fresh processes verified 393,600 active Wasm lane updates. Every output and sequence number matched. The guard returned to zero after every batch. The guarded batches processed 134,677 lane updates per second, with a p99 of 1.10 ms per batch.
