# RL-12a · Restore a live analytics stream with native extensions

The pinned full guest preserves an incremental model, generator, rolling frame and savepoint across divergent branches. Raw save and rewind are still above the design targets.

[Measured results](../../records/RL-12a/02-experiment-and-benchmark.json). The SDK verified a complete 25,000-row stream. The engine loaded 179 native extensions, restored two divergent branches and matched 13 separate rebuild and rewind results.
