# LNG-03a · Lookup for imported WASIX functions

Each library records the import position of every imported function once. Library copies share those positions. The median dense sweep took 2,854,541 ns by scan and 1,958 ns by index. This does not measure the cold start of an interpreter.

[Measured results](../../records/LNG-03a/02-experiment-and-benchmark.json). All 540,672 checks matched the expected import positions or local definitions. Output hashes matched across four alternating process pairs.
