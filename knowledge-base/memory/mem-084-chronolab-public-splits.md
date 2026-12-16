# RL-12d · Separate training and evaluation incidents

The controller separates 240 training and 200 evaluation cases by schema, seed, incident timing and distribution. Both guest runs matched on all 440 cases. Median whole episodes took 199.51 ms with fresh objects and 380.97 ms after a post-import rewind. These measurements include training the initial estimator and took place under high memory pressure.

[Measured results](../../records/RL-12d/02-experiment-and-benchmark.json). All 440 distinct episode results and all 5,408 transitions agreed across the two guest processes. Every chargeback scenario had time for the first claims to reach cash.
