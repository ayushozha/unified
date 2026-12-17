# ENG-13a · Link OmniWorld on Linux and label process memory

Linux OmniWorld reports process PSS and RSS separately from Darwin physical footprint and RSS. Linux PSS apportions shared mappings. Darwin physical footprint uses different accounting.

[Measured results](../../records/ENG-13a/02-experiment-and-benchmark.json). Four ARM Linux guests matched the independent 8 MiB SHA-256 and reported valid guest and host counters. Both Linux targets exercised the same process reader.
