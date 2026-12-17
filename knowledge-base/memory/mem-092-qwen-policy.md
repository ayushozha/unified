# RL-12i · Generate complete incident commands with a CPU LoRA policy

The CPU policy can batch constrained SQL, Python and service commands with one random stream per lane. Eight-call batches improved from 8.662 to 25.131 commands per second, using 83.93 MiB more physical memory. All 3,535 tokens matched.

[Measured results](../../records/RL-12i/02-experiment-and-benchmark.json). Checked 200 paired commands, matching all selected tokens with independent random streams. Real-model unit tests verify full-vocabulary logits, backpropagation and guest acceptance of each revision and query.
