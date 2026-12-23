# ACC-03 · Keep CPU worlds off the cores a GPU job needs

`wlk-cpu-governor` (binary `wasmer-rolloutd`) finds the CPUs that GPU interrupts and threads are tied to, reserves whole physical cores plus a floor per GPU, and confines the pool with cgroup v2. It halves the pool's share when the training job's own cgroup stalls.

Traps confirmed on Linux 6.1:

- An empty write to `cpuset.cpus` means **every** CPU. Freeze the pool instead.
- An offline CPU is accepted in `cpuset.cpus` and silently dropped from `cpuset.cpus.effective`. Always compare the two.
- `cgroup.freeze` finishes in the background. Wait for `frozen 1` in `cgroup.events`, not for a fixed time.
- The pressure averages change every 2 seconds. The `total` counter is live.
- Lowering `memory.max` below current use kills processes at once.

[Measured results](../../records/ACC-03/02-experiment-and-benchmark.json). Beside 8 busy threads, a reserved workload kept 99% of its speed, against 42% without protection. `nice 19` and `cpu.weight=1` matched that and cost the pool less, so do not claim a throughput win. No GPU was available: NCCL starvation is not measured.
