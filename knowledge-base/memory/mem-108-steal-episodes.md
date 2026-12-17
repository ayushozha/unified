# PAR-06 · Balance variable-length episodes without moving a running guest

Idle CPU workers can execute a peer’s unstarted episode while keeping each interpreter and Store on one thread. This schedules whole episodes. It does not migrate a running store between CPU threads.

[Measured results](../../records/PAR-06/02-experiment-and-benchmark.json). Eight release processes checked 1,024 ordered outcomes against fixed assignment for regular and uneven horizons. At least one unstarted job changed workers under the uneven mix.
