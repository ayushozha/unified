# CHK-12a · Share a frozen Linux heap through sealed private mappings

A sealed memory file can supply live private mappings to many children of the same paused Linux heap. Compare proportional set size on Linux. Counting the same clean page once per mapping in RSS disguises sharing.

[Measured results](../../records/CHK-12a/02-experiment-and-benchmark.json). Four ARM Linux guests verified the parent and 32 sibling hashes per run. Each held 32 complete 4 MiB heaps with three private writes. The proportional memory of each shared run was below both copy runs.
