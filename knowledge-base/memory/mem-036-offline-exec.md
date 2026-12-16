# SDK-05 · Offline guest commands and Python execution

Use World.sandbox for local WebC processes. Use World.exec for a typed module export. A cold launch can exhaust a short deadline. Per-call deadlines may only shorten the sandbox limit. No host interpreter is used for guest source.

[Measured results](../../records/SDK-05/02-experiment-and-benchmark.json). All 66 guest launches produced the expected output in two sequential trials of 33.
