# INT-12 · FastMCP CodeMode in offline WASIX Python

INT-12 verified the real FastMCP client, session separation, filtered tool catalog, call limit and cancellation. Median complete request was 1.86 seconds versus 1.37 milliseconds for the built-in provider over five warm observations.

[Measured results](../../records/INT-12/02-experiment-and-benchmark.json). Six requests per provider yielded identical text and exactly twelve authorized tool calls per provider. Full-client cancellation and authorization behavior were tested separately.
