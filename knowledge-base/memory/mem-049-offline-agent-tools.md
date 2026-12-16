# AGT-07 · Python, shell, local API and SQL in one guest workspace

The explicit agent context shares the private workspace between verified shell tools and Python. SQLite transactions control local writes from the API results. The median time for four requests fell from 43.96 ms to 24.99 ms. The first group, including imports, rose from 3.86 s to 9.77 s and final physical footprint rose from 747 MB to 898 MB. The same host process retained caches and ran under memory pressure, so the difference cannot be attributed to grouping alone. Database overflow and invalid input both rolled back the whole batch.

[Measured results](../../records/AGT-07/02-experiment-and-benchmark.json). All 136 persisted labels and totals and all 34 cumulative counts matched independent expectations across both modes.
