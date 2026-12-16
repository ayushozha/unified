# INT-06a · Prime Verifiers tool state

Prime's classic StatefulToolEnv can now inject a private Wasmer world for every rollout. Four tests passed, including asynchronous cancellation during an in-flight model request.

[Measured results](../../records/INT-06a/02-experiment-and-benchmark.json). All 1,799 tool replies matched per path over seven isolated sessions. The template stayed unchanged.
