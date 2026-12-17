# RT-02a · Count the time a live turn waits for a worker

Measure each retained Python turn from its fixed arrival as well as service start. A busy worker cannot postpone scheduled arrivals. The worker assignment is static. OS wake-up time is part of waiting. These local load rates are observations, never promised service levels.

[Measured results](../../records/RT-02a/02-experiment-and-benchmark.json). All 18 processes verified 221,184 turns and 73,728 final live states at six offered rates. The arrival test and the ordinary path agreed on a separate 256-world comparison.
