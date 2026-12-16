# INT-01a · Execute official SandboxFusion Python jobs offline

INT-01a ran Python requests in fresh offline workspaces. All 28 tests passed. Median of four later jobs was 1.72 seconds directly and 2.61 seconds via the adapter. This is a small smoke measurement.

[Measured results](../../records/INT-01a/02-experiment-and-benchmark.json). Five jobs per mode matched expected return codes, stdout and stderr. The SDK example and all 28 release tests passed.
