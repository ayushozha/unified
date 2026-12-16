# INT-12a · Interrupt selected tool-driven Python guests

INT-12a stopped eight waiting guests and replayed each previous tool reply without a second invocation. Median interruption to return was 4.07 ms across 8 waits. The slowest took 4.78 ms.

[Measured results](../../records/INT-12a/02-experiment-and-benchmark.json). All eight interrupted commands returned no final result. Each earlier response could be replayed without a live tool. Eight complete replies and recordings per path matched byte for byte.
