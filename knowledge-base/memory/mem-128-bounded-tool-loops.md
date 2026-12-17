# INT-02b · Bound independent host calls from integer loops

An import-free Wasm program prepares arguments and the host calls the currently authorized function in order. The default exchange limit stays at 63. Caller-owned effects that ran before a failure cannot be rolled back.

[Measured results](../../records/INT-02b/02-experiment-and-benchmark.json). Across four processes per runtime, all 808 checkouts delivered 1,000 arguments in order. The 400 warm samples per side took 3.236 ms median for Unified and 14.488 ms for Monty.
