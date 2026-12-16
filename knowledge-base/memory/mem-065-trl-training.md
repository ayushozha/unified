# INT-04 · Hugging Face GRPOTrainer environments and rewards

The GRPOTrainer factory creates isolated branches and scores each complete or early-stopped episode. The CPU optimizer reproduced its LoRA change in two processes. The adapter cost 2.042 microseconds per warm step at the median.

[Measured results](../../records/INT-04/02-experiment-and-benchmark.json). All 1,799 observation and reward pairs matched per path across seven episodes. The training check recorded a mean return of 1.125 and unchanged base weights.
