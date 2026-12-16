# SDK-01 · An installable Python SDK with pinned checkpoint views

Build wasmer-rl with Maturin from lib/sdk/rl-python. Install the wheel into a clean Python environment and run from outside the checkout. The Python buffer protocol needs the stable 3.11+ ABI. PyBuffer_FillInfo retains the exporter, and the frozen snapshot owns the immutable guest image. Release views promptly.

The [Python workload](../../records/SDK-01/02-experiment-and-benchmark.json) measures acquiring a view separately from hashing the full contents. Reusing the checkpoint avoids duplicating each MiB. That does not remove the cost of reading every byte.
