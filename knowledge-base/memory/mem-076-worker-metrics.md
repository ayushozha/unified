# INF-09b · Monitor live local worker pressure

The local worker measures process CPU, memory, latency, capacity, rejected requests and sandbox outcomes with bounded labels. The default listener remains unchanged. No job input or result text belongs in a label.

[Measured results](../../records/INF-09b/02-experiment-and-benchmark.json). A real loopback client ran five checked jobs in each configuration. The endpoint reported all five completions, no remaining work and nonzero CPU and resident memory.
