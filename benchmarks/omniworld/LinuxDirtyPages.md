# Rewind private pages selectively

Use `CowLinearMemory::rewind_dirty_from` at a quiescent boundary. It returns `Some(n)` for an exact count of discarded operating-system pages, including zero for a clean view. `None` means a complete rewind succeeded. A size beyond the reservation is an error. Existing callers retain full rewind.

A sealed [Linux image](LinuxImages.md) is a prerequisite. The engine checks that the destination maps the same unmodified origin at the same size. It verifies a clean and a written page before relying on Linux pagemap flags. It reads flags through a descriptor belonging to this process and never uses physical addresses. Private and swapped pages are candidates. Each neighboring run needs one discard. If there are more than 64 runs, the process has changed, or any read or discard fails, use the full rewind. No process-wide dirty bits are changed.

Use the [same guest setup](LinuxImages.md). Run `python3 -B benchmarks/wlk/linux_dirty.py` from the root. Each selective rewind must report exactly three private pages. The read-every-page loop charges the cost of bringing clean translations back into use.

## Local measurement

Four Linux guests, each with two virtual CPUs and 1 GiB, ran sequentially in A, B, B, A order. Each loaded a 4 MiB parent and 32 branches. Every branch had all its pages read and three pages changed before the live memory sample. The runner checked every branch and its parent using SHA-256. Each guest then measured 10,001 sparse cycles and 1,001 cycles with one read per page. The warm sparse figures exclude the first cycle. Timing excludes guest boot, digest computation and serial reporting.

| Metric | Full discard | Selective discard |
|---|---:|---:|
| Capture, ms | 0.43 | 0.56 |
| Create branch, µs | 5.13 / 17.29 / 22.54 | 6.38 / 23.75 / 37.63 |
| Reset only, µs | 2.21 / 2.92 / 6.04 | 5.54 / 7.88 / 9.33 |
| Write, reset and check, µs | 6.08 / 9.00 / 11.25 | 9.08 / 11.92 / 14.25 |
| Also read every page, µs | 67.08 / 77.92 / 82.33 | 18.83 / 22.83 / 26.67 |
| Warm sparse steps/s | 155180.03 | 106309.03 |
| Full walks/s | 14802.83 | 51811.38 |
| Linux RSS, MiB | 134.46 / 134.48 | 134.48 / 134.48 |
| Linux PSS, MiB | 6.84 / 6.86 | 6.85 / 6.85 |
| Linux private dirty pages, MiB | 2.85 / 2.87 | 2.86 / 2.86 |
| Mac physical footprint / RSS, MiB | 407.24 / 436.00 | 408.09 / 436.88 |
| Host swap-outs | 0 / 0 | 0 / 0 |

Times in µs show p50 / p95 / p99. Capture shows the median of two runs. Linux counters and host swap-outs show both runs separately. RSS counts resident mappings, including pages mapped more than once. Proportional set size (PSS) divides a shared page across its mappings. Use PSS to assess the cost of these 32 branches. The Mac readings are medians for the full QEMU process. System-wide swap activity can come from other programs.

The median sparse cycle changed by 49.29% and the full walk changed by -71.92%. A short reset can defer page faults to the next turn. These [measurements](../../records/CHK-11/02-experiment-and-benchmark.json) cover heap operations on virtualized ARM Linux. They do not establish a complete Python turn time or physical x86-64 performance.
