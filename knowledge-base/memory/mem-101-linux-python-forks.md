# CHK-12b · Keep initialization zeroed on Linux Python forks

Private images can back a new Python world without exposing its parent heap to startup code. The separate CHK-12 goal still needs physical Linux latency measurements.

[Measured results](../../records/CHK-12b/02-experiment-and-benchmark.json). The four ARM Linux timing trials matched native Python across 20,004 resets and turns. Three additional guests verified 768 child states and the parent after each group of eight. The standalone Wasm start test passed on both Linux architectures.
