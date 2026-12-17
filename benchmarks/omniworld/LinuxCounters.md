# Linux process memory

Read `memory_counters` with the worker's `memory` pair. Both numbers are bytes. Darwin returns physical footprint and resident set size (RSS). Linux returns proportional set size (PSS) and RSS. Linux apportions a page between all its mappings for PSS and counts each resident mapping for RSS. Never convert one operating system's first metric into the other. A pair of zeros marks missing measurements.

On Linux the reader tries `/proc/self/smaps_rollup` first and then sums each mapping in `/proc/self/smaps`. The latter can cost more and round each mapping to KiB. The reader checks units, exact names and sums. No pathname leaves the process.

## Measurement

Use the [Linux guest setup](LinuxImages.md) and run `python3 -B benchmarks/wlk/linux_counters.py` from the checkout root. The same optimized binary collected the two counters in four fresh ARM Linux guests. Each trial allocated 8 MiB, updated a byte before each sample and verified the final digest against an independent calculation. Each mode has 2,000 warm samples. Only the read and parse were timed.

| Source | p50 µs | p95 µs | p99 µs | Guest PSS / RSS per trial, MiB | Host footprint / RSS median, MiB |
|---|---:|---:|---:|---:|---:|
| All mappings | 50.83 | 60.13 | 73.79 | 11.89 / 11.89 and 11.89 / 11.89 | 518.06 / 546.80 |
| Rollup | 13.79 | 16.96 | 17.75 | 11.88 / 11.88 and 11.88 / 11.88 | 518.03 / 546.77 |

The [host observations](../../records/ENG-13a/02-experiment-and-benchmark.json) cover the whole QEMU process. The Linux observations cover only the running test. This exercise checks process measurements and linking. It does not validate Linux training or an end-to-end service latency objective.
