# RL-22 · Estimate the value of the command at the live fork

Eight continuations estimate the value of the first independent command. Only choices within that command receive credit. Each cost comparison uses the same sampled commands from the same initial weights. Independent one-step probes do not measure generalization.

[Measured results](../../records/RL-22/02-experiment-and-benchmark.json). All 32 episode traces and terminal grades matched across the two credit rules. A real turn-local update changed the adapter and left the frozen base intact.
