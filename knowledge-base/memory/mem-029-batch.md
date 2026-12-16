# SDK-07 · Parallel batches with ordered publication

Each worker owns a private store. Parallel results must be collected in index order before choosing the first error and publishing the new lane states. An omitted reset seed skips only that lane.

The [batch check](../../records/SDK-07/02-experiment-and-benchmark.json) verified 82,080 transitions. With four workers throughput increased about 6% while the 99th percentile increased about 26%.
