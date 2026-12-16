# SDK-04 · Configured world creation in Rust and Python

Use World.create for one environment and World.builder(source).pages(n).fuel(m).compile() for repeated creation in Python. The [Rust builder](../../vendor/wasmer-next/lib/sdk/world/README.md) follows the same pattern with consuming setters. Clone a Rust builder to keep the template. Each Python setter returns a new configuration.

The [construction check](../../records/SDK-04/02-experiment-and-benchmark.json) attempts memory growth on every call. Preserve the distinction between compilation time and the cost of creating another world from a compiled program.
