# SDK-15 · Resource settings and interruption

Use native Cranelift fuel for repeatable instruction charges. Use a wall deadline only as a safety backstop. Reject unsupported resource settings. The first implementation woke the timer on every call and lost 36% throughput in one sequential trial. Reusing an earlier check avoids that signaling. The final six alternating pairs measured 18.13 and 17.71 microseconds median. Variability across runs precludes claiming a speedup.

[Measured results](../../records/SDK-15/02-experiment-and-benchmark.json). All 49,164 guest results matched the expected even integers. All twelve trials consumed identical fuel and call counts.
