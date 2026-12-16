# CI-04 · Guard OmniWorld guest access and validate buffer descriptors

CI-04 cleared the shared-to-mutable borrow error without suppressions. Nine engine tests and one fleet test passed. The 256-step digest is unchanged. Median time moved from 10.13 to 11.71 microseconds and final physical memory rose by about 8.2 MB. The runs took place at different times.

[Measured results](../../records/CI-04/02-experiment-and-benchmark.json). All 256 binary results, eight terminal fingerprints and transaction states matched the earlier PAR-05 trace.
