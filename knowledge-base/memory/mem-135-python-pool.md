# INT-02i · Reuse compiled Python in one open pool

Keep the verified package, runtime and compiler in one offline client. The compiled adapter starts that client only on its first WASIX fallback. A checkout captures its owner before script validation, so it can finish after pool exit or reentry. Never reuse guest globals, writable files, callbacks or tapes across checkouts.

[Two opposite orders](../../records/INT-02i/02-experiment-and-benchmark.json) gave 30 warm checkouts per build. Median time for opening Python, writing a file, reading it five times and closing the sandbox fell from 1,229 to 182 ms. Later feeds took about 238 µs on both builds. A first checkout still took about 1.2 seconds. The guest inside the archive labeled 3.13.5 reported CPython 3.13.0rc2.

Run `benchmarks/wlk/checkout_phases.py` with the two extracted release wheels. Compare the same adapter and lifecycle on both sides. Keep FastMCP 3.4.16 tests with their pinned Monty 0.0.17 in a separate environment from the Monty 1.7.0 comparison.
