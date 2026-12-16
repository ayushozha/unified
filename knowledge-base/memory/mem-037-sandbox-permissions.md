# SEC-08 · Offline package and command permissions

Validate every package and named dependency before ingestion. A supplied empty manifest grants nothing. The standard binding keeps its previous defaults without a manifest. In one 100-call trial median command latency moved from 78.61 to 79.01 ms. The p99 increased from 96.93 to 158.90 ms. This one trial cannot attribute the tail change to a single cause.

[Measured results](../../records/SEC-08/02-experiment-and-benchmark.json). Both coreutils trials matched all 101 expected lines, with and without explicit grants.
