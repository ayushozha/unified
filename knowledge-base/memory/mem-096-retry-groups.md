# RL-21 · Retain two earlier states for one bounded recovery attempt

One retry can branch up to two steps earlier when all eight grades agree below full score. The first attempt in the controlled comparison was deliberately collapsed to test the recovery mechanism. Natural incidence requires a separate training run.

[Measured results](../../records/RL-21/02-experiment-and-benchmark.json). All original and retried command traces matched the restart control across four deliberately collapsed groups. A live test recovered a nonzero adapter gradient from eight zero grades.
