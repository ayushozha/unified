# PAR-05 · Bounded binary simulation results in guest memory

PAR-05 matched all 256 turns. The warm median dropped from 32.63 to 10.13 microseconds. The slowest 1% did not improve. The 99th percentile rose from 424.88 to 429.04 microseconds.

[Measured results](../../records/PAR-05/02-experiment-and-benchmark.json). Both paths agreed on 256 complete replies across eight starting states, all eight final fingerprints and the SQLite transaction flags. Every episode reached a terminal state.
