# LNG-21 · Measure real application calls from the OmniWorld host

LNG-21 verified 3,084 real HTTP replies over three comparisons. The latency target remains open. The two further direct measurements ranged from 60.17 to 155.79 microseconds for FastAPI and 92.71 to 128.38 microseconds for Flask. Do not use a raw byte call to claim application latency.

[Measured results](../../records/LNG-21/02-experiment-and-benchmark.json). The initial run matched all 1,028 replies with an independent digest and two further comparisons matched 2,056 more. Both latency indicators were false.
