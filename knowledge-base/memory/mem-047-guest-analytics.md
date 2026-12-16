# LNG-03 · Pandas and DuckDB inside the Python guest

Use nullable integers before grouping data. A temporary view lets DuckDB query the same frame without a second copy of the input file. Pandas had a warm median of 0.946 ms. Registering the frame, querying and cleaning it up in DuckDB took 9.686 ms. Time outside the query samples was 93.25 and 58.62 seconds respectively. The two interpreters share the same sandbox and compiled caches. macOS reported active memory compression and swap use during this run, so the difference in memory totals cannot be assigned to either library alone.

[Measured results](../../records/LNG-03/02-experiment-and-benchmark.json). Both engines matched the independent reference on all 528 grouped rows across 66 queries.
