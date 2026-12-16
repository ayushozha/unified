# DET-07 · Routing across 1,024 WLK kernels

Use Switch::network before spawning the first task on each kernel. Each kernel can bind the same TCP and UDP service port on its own address. A listener must disappear when its kernel goes away. A stream copy fault leaves the data queued, a zero-length UDP datagram is a message, and a write half-close still drains queued bytes.

Run `python3 benchmarks/wlk/switch.py` on an idle Mac. Five 1,024-kernel processes delivered 81,920 verified warm pairs at 237,091 per second. A pair is an HTTP request over TCP plus an eight-byte UDP tag. Median latency was 3.458 microseconds and p99 was 11.709 microseconds. This fixture measures sequential kernel syscalls with synthetic guest memory. The 257,983,088-byte live footprint includes 1,024 kernels and all their test state.

See [the benchmark](../../records/DET-07/02-experiment-and-benchmark.json) and [the scope of verification](../../records/DET-07/03-blast-radius.md).
