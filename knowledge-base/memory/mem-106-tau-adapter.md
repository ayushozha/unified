# RL-28d · Tau-bench transcript replay in a private Python guest

Load the pinned retail and airline test environments with separate agent and simulator views. Use recorded simulator replies to reconstruct the task from a clean database and grade complete transcripts. The adapter checks supplied transcripts from the original Tau-bench test environments. Its fixture has a calculator call and a response, with no exchange. The expected reward is zero. It does not generate user messages or establish a live model pass rate.

[Measured results](../../records/RL-28d/02-experiment-and-benchmark.json). The incremental and complete transcript paths matched on ordered tool outputs, stops and reward for six retail transcripts each. A missing exchange received zero credit.
