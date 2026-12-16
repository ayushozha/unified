# INT-07 · Gymnasium scalar and vector environments

Use disabled autoreset for the Gymnasium vector adapter. Keep the last observation private, reset only selected lanes, and reject stepping until all finished lanes have reset. Use the upstream environment checker and SyncVectorEnv to evaluate parity.

The [comparison](../../records/INT-07/02-experiment-and-benchmark.json) verified 41,040 lane transitions.
