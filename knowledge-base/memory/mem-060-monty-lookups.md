# INT-02 · Pydantic Monty lookups inside a live WASIX guest

INT-02 matched 60 Monty feeds and their callbacks. The median warm WASIX feed took 283 microseconds versus 44 with the Monty worker. Tested with the official 1.7.0 worker and a pinned Python 3.13.5 guest.

[Measured results](../../records/INT-02/02-experiment-and-benchmark.json). All 60 feeds per runtime produced the same host requests, returned values and final digest across three independent sessions.
