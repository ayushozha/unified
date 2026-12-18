# INT-02c · Reduce records returned by scoped callbacks

Fold integer fields of bounded callback records in metered Wasm. Keep the last row, batch, iteration variable and accumulator available for later feeds. Different schemas, credit limits, partial batches, changing replies and interference between fields were tested.

[Measured results](../../records/INT-02c/02-experiment-and-benchmark.json). The 808 verified checkouts each made 20 real calls involving 2,000 records. The two Python drivers returned identical results. The warm medians were 3.066 ms for Unified and 4.470 ms for Monty.
