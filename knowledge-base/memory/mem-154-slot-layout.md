# INT-02r · Reuse a checked table layout on matching library copies

Two loads of the same module can start at different table or memory bases or follow different dependencies. A changed cursor can require a new export slot or overflow.

Retain one complete, successfully checked pair of maps only for the original immutable metadata allocation and an exact match of base, table and incoming cursor. Recompute any mismatch with the original checks.

Warm open p50, p95 and p99 moved from 40.92, 43.60, 45.16 ms to 37.93, 41.31, 42.01 ms. Full checkout moved from 47.81, 51.30, 52.65 ms to 44.35, 48.76, 50.55 ms. The median later feed moved from 207.9 to 212.3 µs. Median footprint after 16 sessions moved from 479.16 to 473.84 MiB and RSS from 690.71 to 678.66 MiB. These are process observations.

Warm open p50 fell from 40.92 to 37.93 ms and complete checkout from 47.81 to 44.35 ms. Warm open and complete checkout medians decreased in all six passes. The changes cleared the comparison rule for both phases. No later-feed speedup was established.

The ten-pass follow-up used the same binaries. R alone lowered warm open from 42.20 to 39.07 ms, a 7.41% reduction. The open result repeated. Full checkout moved from 49.26 to 46.07 ms. Its earlier clear win did not repeat. Q and R together lowered warm open from 42.20 to 37.87 ms and full checkout from 49.26 to 44.86 ms. Against R alone, adding Q reduced open by 3.07% and full time by 2.64%. All ten medians improved for both phases against either control. Cold open was lower in only five of ten combined runs against either control.

See the [checkout experiment](../../records/INT-02r/02-experiment-and-benchmark.json) and [validation limits](../../records/INT-02r/03-blast-radius.md).
