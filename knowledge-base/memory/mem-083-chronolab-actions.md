# RL-12c · Run the model and ledger through twelve numerical actions

The fitted guest produced 32 live observations per step and matched all 24 text and byte transitions after rewind. Across four pairs the byte median was 34.81 ms versus 21.73 ms for JSON. The byte p95 was lower, at 57.93 ms versus 96.81 ms. System compression and background load varied.

[Measured results](../../records/RL-12c/02-experiment-and-benchmark.json). All eight native processes matched the same 24-transition digest and final book and model state. The guest rejected an unknown action and a post-terminal call.
