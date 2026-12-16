# INF-09a · Live turn latency and resident world density

Count only transitions that advance the world. Keep modified snapshots alive until the coordinator finishes sampling memory. A short test on a busy machine cannot predict a production service level.

[Measured results](../../records/INF-09a/02-experiment-and-benchmark.json). The five worker counts produced 184,320 exact transitions and 61,440 matching final states. The real 1,000-turn run restored five matching checkpoints.
