# PAR-05a · Binary calls into a live OmniWorld Python interpreter

Use call_bytes for trusted one-argument Python handlers. Copy from the live guest result before releasing it. Never keep its address after a call. Median time for the 512-byte round trip was 42.21 μs with hexadecimal text and 1.42 μs with the direct method. Use the [reproduction guide](../../benchmarks/wlk/omni_bytes.md) for private test fixtures.

[Measured results](../../records/PAR-05a/02-experiment-and-benchmark.json). All 514 outputs matched the input in reverse order. Both processes matched the independent expected SHA-256 digest.
