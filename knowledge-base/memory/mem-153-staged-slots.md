# INT-02q · Stage each slot and its optional table write together

An element segment may have written a slot before an alias asks for a different function. A duplicate cannot overwrite the first function or create an extra rollback entry.

Keep the index and optional write in one store-local ordered map. A matching claim succeeds unchanged, a different index fails, and only explicit alias resolution replaces a pending write.

Warm open p50, p95 and p99 moved from 40.92, 43.60, 45.16 ms to 39.96, 42.53, 44.35 ms. Full checkout moved from 47.81, 51.30, 52.65 ms to 46.64, 50.37, 52.55 ms. The median later feed moved from 207.9 to 205.0 µs. Median footprint after 16 sessions moved from 479.16 to 478.10 MiB and RSS from 690.71 to 682.37 MiB. These are process observations.

Warm open p50 moved from 40.92 to 39.96 ms. Complete checkout moved from 47.81 to 46.64 ms. The standalone trial did not establish a speedup. Open and complete checkout medians improved in five of six passes but the paired comparison was inconclusive.

See the [checkout experiment](../../records/INT-02q/02-experiment-and-benchmark.json) and [validation limits](../../records/INT-02q/03-blast-radius.md).
