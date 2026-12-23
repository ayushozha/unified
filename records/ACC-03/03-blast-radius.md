# ACC-03 · Blast radius

## What changed

- New crate `wlk-cpu-governor` in `vendor/wasmer-next/wlk/crates/cpu-governor`, with the `wasmer-rolloutd` program.
- One new member line in the `wlk` workspace and one new entry in its lockfile. No third-party dependency was added.
- `benchmarks/wlk/cpu_governor.py` runs the tests and the benchmark in a Linux guest.

## Who is affected

Nobody until an operator runs `wasmer-rolloutd` or an embedder uses the crate. When it runs, it changes only the pool's cgroup, and it may enable controllers in that cgroup's parent.

## Measured cost and effect

One Linux 6.1 ARM64 guest with 4 virtual CPUs, 5 rounds, on a machine other builders were using (1-minute load 18 before, 14 after). The pool is 8 busy threads. Training speed is relative to running alone.

| Protection | Pinned training | Floating training | Pool throughput (rounds/s, pinned case) |
| --- | --- | --- | --- |
| None | 42% | 39% | 133,096 |
| `nice 19` | 99% | 99% | 99,067 |
| `cpu.weight=1` | 100% | 99% | 98,271 |
| Governor | 99% | 100% | 78,307 |

**The governor did not beat the simple settings on CPU throughput**, and the pool got about 20% less work done, because the governor never touches reserved cores. Its extra protection covers hyper-thread siblings, memory and interrupts. This guest has no hyper-threads and the benchmark has no memory contention, so that benefit is not measured.

Wake-up delay is not usable as evidence. An idle virtual CPU takes about 0.3 ms to wake under Apple's hypervisor, so CPUs kept busy by the pool look faster. At p50 the governor matched the idle machine (323 µs against 330 µs). Its p99 was worse (1,108 µs against 658 µs), driven by one round of five.

A plan takes 9.9 µs at p50. A full tick takes 0.24 ms, or 5.6 ms with 1,000 more processes.

## Edge cases found

EC-430 to EC-439 in `knowledge-base/blast-radius-and-edge-cases.md`. The dangerous one is EC-430: an empty `cpuset.cpus` means every CPU.

## Not covered here

- **Real GPUs.** GPU discovery is tested on fixture directories written from the kernel's file formats. NCCL starvation is not measured.
- A running `PoolAdmission` cannot change its limit, so an embedder must act on the changing world count itself.
- `cpuset.mems`, a parent's `memory.max` and shared L3 caches are not considered.

## Revert

`git revert -m 1 <merge_sha>`. Limits already written stay until the pool's cgroup is removed.
