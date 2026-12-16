# RL-12b · Settle orders in the model transaction

The live settlement book posts balanced integer cents and inventory changes in the same transaction as fitted-model records. The separate host check used pandas 3.0.6. The pinned guest uses WASIX pandas 3.0.4.

[Measured results](../../records/RL-12b/02-experiment-and-benchmark.json). All 13 measured guest results matched, including every journal row, inventory change, generator position, frame and fitted model. The guest also reproduced opposite committed and rolled-back futures.
