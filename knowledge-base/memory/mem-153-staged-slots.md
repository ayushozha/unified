# INT-02q · Stage each slot and its optional table write together

An element segment may have written a slot before an alias asks for a different function. A duplicate cannot overwrite the first function or create an extra rollback entry.

Keep the index and optional write in one store-local ordered map. A matching claim succeeds unchanged, a different index fails, and only explicit alias resolution replaces a pending write.

Warm open p50, p95 and p99 moved from 40.92, 43.60, 45.16 ms to 39.96, 42.53, 44.35 ms. Full checkout moved from 47.81, 51.30, 52.65 ms to 46.64, 50.37, 52.55 ms. The median later feed moved from 207.9 to 205.0 µs. Median footprint after 16 sessions moved from 479.16 to 478.10 MiB and RSS from 690.71 to 682.37 MiB. These are process observations.

Warm open p50 moved from 40.92 to 39.96 ms. Complete checkout moved from 47.81 to 46.64 ms. The standalone trial did not establish a speedup. Open and complete checkout medians improved in five of six passes but the paired comparison was inconclusive.

The ten-pass follow-up used the same binaries. Q alone lowered warm open from 42.20 to 41.22 ms, a 2.32% reduction. Open now passed the comparison rule. Full checkout moved from 49.26 to 48.28 ms and remained inconclusive. Q and R together lowered warm open from 42.20 to 37.87 ms and full checkout from 49.26 to 44.86 ms. Against R alone, adding Q reduced open by 3.07% and full time by 2.64%. All ten medians improved for both phases against either control. Cold open was lower in only five of ten combined runs against either control.

See the [checkout experiment](../../records/INT-02q/02-experiment-and-benchmark.json) and [validation limits](../../records/INT-02q/03-blast-radius.md).
