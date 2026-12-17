# RL-12k · Train a CPU policy and check the complete incident holdout

The CPU run separates command savings from learning and wall time using matched replay and fresh greedy evaluations. A single seed measures the selected adapters on these 200 synthetic incidents.

[Measured results](../../records/RL-12k/02-experiment-and-benchmark.json). The 120 replay and shared-prefix training groups produced identical transcripts, final weights and 200 greedy evaluation traces. Sharing reduced training calls from 4,928 to 3,248. All five runs evaluated the same 200 cases.
