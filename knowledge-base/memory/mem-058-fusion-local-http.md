# INT-01 · SandboxFusion Python requests on a local HTTP listener

INT-01 verified the official SandboxFusion client against fresh WASIX Python jobs and 15 HTTP checks. Median complete job time was 1.47 seconds directly and 1.70 seconds over HTTP on the short sequential trace.

[Measured results](../../records/INT-01/02-experiment-and-benchmark.json). The two paths returned identical expected results for ten total jobs. All 15 HTTP tests and the command-line example passed. The listener closed.
