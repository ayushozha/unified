# INT-02v · Look up first-export names by index in dense modules

A function can have an empty export name or several aliases. Indices may have gaps or cover a range too sparse to index directly.

Collect first aliases in declaration order. Compact only if the entire index range fits the original key and value payload. Use checked offsets, bounds checks and an explicit missing entry. Empty, sparse or unreserved ranges retain the ordered map.

Warm open p50, p95 and p99 moved from 42.20, 43.45, 44.94 ms to 41.51, 43.06, 44.53 ms. Full checkout moved from 49.26, 51.12, 52.55 ms to 48.59, 50.18, 52.22 ms. The median later feed moved from 224.5 to 226.5 µs. Median footprint after 16 sessions moved from 478.70 to 474.27 MiB and RSS from 683.73 to 677.00 MiB. These are process observations.

Warm open p50 moved from 42.20 to 41.51 ms and complete checkout from 49.26 to 48.59 ms. Cold open p50 was 1,244.17 ms on the control and 1,245.71 ms on the candidate. The standalone trial did not establish a speedup for both warm open and complete checkout. The candidate had lower medians in 9 of 10 passes for open and 9 of 10 for complete checkout.

See the [checkout experiment](../../records/INT-02v/02-experiment-and-benchmark.json) and [validation limits](../../records/INT-02v/03-blast-radius.md).
