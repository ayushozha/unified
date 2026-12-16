# Bounded storage for paused memories

Use `CowSnapshotPool::new(capacity, pages)` to reserve a fixed number of virtual memory mappings and reference-counted handles per worker. Pass a paused linear memory to `try_capture` or call `WorldExecutor::checkpoint_slot_in` to include instance state and an application context. Existing allocation-based methods remain available.

A busy result means that the memory is in use or that another owner can still see every slot. Release old snapshots or defer the request. The pool never grows to accept an extra snapshot. A weak handle counts as a reader because it might still be upgraded. World capture consumes its context on all paths. Metadata such as tables and modules can still require separate allocations.

Keep a pool inside one trust boundary. Idle slots retain data. If memory must be wiped upon release, use private snapshots. The pool rejects such captures. A live handle remains valid after the pool is dropped.

## Rolling eight images on an Apple M3 Max

Each of two sequential optimized processes updated one of sixteen Wasm pages before capture. The first measurement is separate. Each remaining sample includes releasing the oldest handle and capturing one MiB. The check compared every byte to the original memory and rehashed each image before dropping it. The streams matched across 10,001 images per path. The reserved path used exactly eight addresses.

| Warm measurement | Fresh mapping | Reserved pool |
| --- | ---: | ---: |
| Samples | 10,000 | 10,000 |
| Median | 42.083 µs | 37.333 µs |
| p95 | 79.334 µs | 73.666 µs |
| p99 | 113.792 µs | 107.417 µs |
| p99.9 | 311.295 µs | 180.095 µs |
| p99.99 | 839.167 µs | 1,701.887 µs |
| Captures per timed second | 22,472 | 24,013 |
| Final physical footprint | 10.88 MiB | 10.88 MiB |
| Final resident memory | 12.38 MiB | 11.22 MiB |

Median latency fell 11.3% and p99 fell 5.6% in this run. The p99.99 estimate more than doubled and depends on roughly one observation in each sample. The host compressed memory and read pages from swap in both processes. There were no recorded swap-outs in either interval. These counters include other workloads. Equal physical footprint gives no evidence of higher density here.

The timer excludes mutations, validation, guest work and world metadata. A complete world rewind is a different operation. Linux x86_64 passed the five storage tests under emulation. It uses a copy where macOS can remap. Neither native Linux latency nor Linux arm64 was measured.

Run `python3 -B benchmarks/wlk/snapshot_pool.py` with the nightly toolchain on macOS. See [recorded measurements](../../records/RT-03/02-experiment-and-benchmark.json).
