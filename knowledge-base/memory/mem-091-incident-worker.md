# RL-12h · Keep one live incident worker across rollout groups

An optimized interpreter and independent grader support one shared prefix and eight saved continuations. In a serial local test the rate including shared setup rose from 3.023 to 4.046 graded branches per second. Worker startup took about 9.8 seconds. This excludes neural inference.

[Measured results](../../records/RL-12h/02-experiment-and-benchmark.json). All 24 paired continuations matched across three compound cases. Reopening and replaying used 144 tool commands. Sharing the same prefix used 81. Controller tests exercised all nine slots, stale handles and cleanup.
