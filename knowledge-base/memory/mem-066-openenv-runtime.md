# INT-05 · OpenEnv runtime provider for discrete Wasmer worlds

OpenEnv clients now run against separate Wasmer branches using a local RuntimeProvider. The median warm client call took 212.875 microseconds. A direct step took 7.916 microseconds.

[Measured results](../../records/INT-05/02-experiment-and-benchmark.json). All 1,799 observation, reward and done tuples matched on each path. The seven remote sessions each reported 257 steps.
