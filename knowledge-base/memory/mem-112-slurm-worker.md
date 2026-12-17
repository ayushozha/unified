# INF-02a · Run a single offline worker with Slurm

A single Slurm task can run the offline ChronoLab worker from a staged directory or an Apptainer image. The job must trust the packaged fixtures, executable and scheduler. Separate compile caches increase launch time. No multi-node scaling claim.

[Measured results](../../records/INF-02a/02-experiment-and-benchmark.json). All four processes produced matching replies and private grades for 128 turns, with no retained snapshots. Both fresh caches were populated and removed. The Linux scheduler separately returned matching full grades for direct and container runs.
