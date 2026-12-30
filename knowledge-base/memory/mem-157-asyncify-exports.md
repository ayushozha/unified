# INT-02u · Check Asyncify export names directly on native modules

Selecting support by type would silently change the behavior of modules with all five export names but a wrong signature. Asking a non-native backend for native metadata is also invalid.

Check all five exact names against the verified sys module index. Use the existing public iterator on any other backend. Leave type and instance checks in Asyncify::new.

Warm open p50, p95 and p99 moved from 40.92, 43.60, 45.16 ms to 40.78, 46.69, 48.03 ms. Full checkout moved from 47.81, 51.30, 52.65 ms to 47.74, 55.45, 56.69 ms. The median later feed moved from 207.9 to 219.9 µs. Median footprint after 16 sessions moved from 479.16 to 471.35 MiB and RSS from 690.71 to 675.42 MiB. These are process observations.

Warm open p50 moved from 40.92 to 40.78 ms and complete checkout from 47.81 to 47.74 ms. The standalone trial did not establish a speedup. The open median decreased in four of six passes and the complete median in three of six. All phase comparisons were inconclusive.

See the [checkout experiment](../../records/INT-02u/02-experiment-and-benchmark.json) and [validation limits](../../records/INT-02u/03-blast-radius.md).
