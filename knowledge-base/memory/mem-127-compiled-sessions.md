# INT-02a · Compile a bounded integer feed without opening CPython

An opt-in feed adapter lowers bounded integer code to isolated, metered Wasm. It retains numeric globals and falls back to the usual WASIX Python before effects. The comparison uses 42 warm samples per workload and six first uses per runtime. The host-only counter excludes the independent Monty process.

[Measured results](../../records/INT-02a/02-experiment-and-benchmark.json). All 576 feed results and ordered tool arguments agreed across 18 processes. The four warm medians were 3.44 to 9.47 times faster than Monty. The host timings exclude separate worker startup and shutdown.
