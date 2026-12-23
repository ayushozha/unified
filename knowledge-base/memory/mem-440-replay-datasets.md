# RL-19 · Export recorded runs to Arrow and Parquet

`vendor/wasmer-next/lib/sdk/replay-dataset` converts episode JSON Lines and WLKR tapes into a versioned trajectory table, and stores branch trees that the caller describes. It does not record anything itself. Nothing in the repo saves a tree when `World::fork` is called.

- The recorders keep the observation **after** each step. The table pairs an action with the observation **before** it. `next.observation.state` is set only on an episode's last row.
- `ParquetRecordBatchReader` drops schema metadata. Check the version on the builder.
- On macOS, growing a new large buffer for every row group made the footprint grow with the run, although live heap was flat. Allocate the next buffer at the size of the last one. Check `ri_phys_footprint` over a long run, not only the heap.

[Measured results](../../records/RL-19/02-experiment-and-benchmark.json). Parquet took 5.4 bytes per scalar step against 83 for JSON Lines, and converting was 5.3 times faster than PyArrow. Reading single rows is slower than JSON Lines, so read batches.
