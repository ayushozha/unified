# INT-02d · Share a boot image and save displaced guest sessions

Preserve state in a mounted executor until its owner goes away or a checkout displaces it. Share only the immutable initial state across workers. Tested traps, timeouts, malformed layouts, memory growth, function tables, displaced sessions, repeated creation and thread ownership.

[Measured results](../../records/INT-02d/02-experiment-and-benchmark.json). All 41,040 partial sums matched. Warm ten-turn sessions fell from 59.792 to 4.833 µs at the median and from 78.292 to 10.458 µs at the 99th percentile.
