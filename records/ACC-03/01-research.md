# ACC-03 · Research: a CPU and memory governor for GPU nodes

## Problem

A GPU training node (for example 8xH100) has many spare CPU cores and a lot of spare RAM. We want to run CPU worlds there. The danger is that the worlds take time or memory from the GPU driver's interrupt handlers, NCCL's proxy threads or the data loaders. A few milliseconds of delay on one of those can stall every GPU in the job. The register says what is missing: "Add cgroup/cpuset reserve guard leaving GPU driver cores untouched."

## What I searched and what already exists

I ran `git grep -liE 'cpuset|sched_setaffinity|cgroup|smp_affinity'` over the repository, and read the crate list in `vendor/wasmer-next/wlk/crates`, the register rows and the records for RT-04, PAR-09b, INF-09b and SEC-22.

| Existing part | What it does | Used here |
| --- | --- | --- |
| `lib/sdk/world/src/batch/placement.rs::WorkerPlacement` (RT-04) | Pins one pool worker to one CPU inside the mask it inherited. `allowed_cpus()` reads that mask. | Unchanged. A pool started inside the governed cgroup sees only the CPUs we grant through `allowed_cpus()`. |
| `lib/sdk/world/src/admission.rs::PoolAdmission` (PAR-09b) | Caps the lanes and memory of one process. Its limit is fixed at construction and it knows nothing about the machine. | Unchanged. The plan's `worlds` number is what an embedder passes as `max_lanes`. |
| `sdk/rl-python/.../fusion_server.py` `/metrics` (INF-09b) | Reports a worker's own CPU time and resident memory. | Not usable. It does not see the training job. |
| `vendor/wasmer-engine/lib/outer-jail` (SEC-22) | Seccomp and Landlock jail. It mentions cgroups only as system call names and never writes a cgroup file. | Nothing to reuse. The guest boot helper `benchmarks/security/linux_guest.py::boot` is reused for tests. |
| `wlk/crates/kernel/src/sched.rs::sys_sched_setaffinity` | A guest's own affinity mask. | Not related to host CPUs. |

Nothing in the tree reads the host's topology, finds GPU interrupts, writes a cgroup or reads pressure (PSI).

## References followed

I cite these from knowledge. The brief forbids network calls to outside services, so I did not re-read them today. The kernel behaviour I depend on was checked in the local Linux 6.1 guests instead (see below).

- **Kubernetes CPU Manager, static policy** (kubernetes.io, "Control CPU Management Policies on the Node"): `--reserved-cpus` names CPUs that are never handed out, a reservation given as a count takes the lowest-numbered physical cores, and `full-pcpus-only` never splits a physical core between two owners.
- **Kubernetes Topology Manager**: prefer CPUs on the device's own NUMA node. We use the same fact the other way round: the pool gives back cores on GPU nodes first.
- **Kubernetes Node Allocatable** ("Reserve Compute Resources for System Daemons"): allocatable = capacity - reservations.
- **systemd resource control** (`systemd.resource-control`): `AllowedCPUs=`, `CPUWeight=`, `MemoryHigh=` as the main limit and `MemoryMax=` as the last line of defence, inside a delegated subtree.
- **Linux `cgroup-v2` and `psi` documentation**.

## Kernel facts checked in the guests (Debian 6.1, ARM64 and x86-64)

- cgroup v2 with `cpuset`, `cpu` and `memory`, plus per-cgroup `cpu.pressure` and `memory.pressure`, is available in both.
- Writing an empty string to `cpuset.cpus` succeeds and gives the group **every** CPU. "No spare cores" must therefore never be written as an empty set.
- An offline CPU is accepted in `cpuset.cpus` and silently left out of `cpuset.cpus.effective`. Its `topology` directory disappears.
- The averages in `cpu.pressure` change only about every 2 seconds, but `total` is live. My first assumption was that both were delayed. The probe showed `total` growing by about 255 ms per 256 ms.
- `effective_affinity_list` gives the CPU that really receives an interrupt, even when the allowed mask covers every CPU.

## Options compared

1. **Lower priority only (`nice 19` or `cpu.weight=1`).** Simple, but the pool still runs on the driver's cores and their hyper-thread siblings. Used as a measured comparison.
2. **A fixed cpuset written by hand.** Protects the cores, but has to be worked out per machine, does not follow interrupt moves, and does not react when the training job itself needs more.
3. **`cpuset.cpus.partition`.** Would keep the training job off the pool's cores, which is the opposite of what we want.
4. **A planner plus cgroup v2 writer plus pressure loop (chosen).**

## Design

New crate `vendor/wasmer-next/wlk/crates/cpu-governor` (`wlk-cpu-governor`, binary `wasmer-rolloutd`). It uses only `std`, because everything it needs is a file.

- **`Discovery`** reads `/sys` and `/proc` under a root directory that tests can replace. It finds online CPUs, physical cores, NUMA nodes, `isolated` CPUs, GPUs on the PCI bus, GPU interrupts (from `/proc/interrupts` and `/proc/irq/N`), and threads of processes that hold a GPU device file open. A thread or interrupt counts as *pinned* only if its CPU set is smaller than one NUMA node. A wider mask says nothing about which core is needed, so it is counted as *floating* and covered by the per-GPU core reserve and by pressure.
- **`plan`** is a pure function. It reserves pinned, isolated and explicitly listed CPUs, widens each to its whole physical core, tops up to a floor of cores per GPU on that GPU's node, then adds cores for the operating system. The rest is spare. Memory for the pool is `MemAvailable` plus what the pool already uses, minus the reserve. Worlds admitted is the smaller of what the CPU and memory allow.
- **`PoolCgroup`** writes `cpuset.cpus`, `cpu.weight`, `memory.high` and `memory.max`, and checks `cpuset.cpus.effective`. If the kernel did not grant exactly what was asked, or nothing is spare, it freezes the pool (`cgroup.freeze`).
- **`Governor::tick`** repeats discovery, reads the training job's own pressure `total`, and halves the pool's share when the job stalls. It adds a tenth back per calm tick.

`cpu.max` is not used. A quota equal to the size of the cpuset adds nothing but throttling jitter, and the cpuset plus the lowest `cpu.weight` already bound the pool.

## Expected blast radius

- New crate and one new workspace member line. No existing crate depends on it, and no engine file changes.
- The risk is in wrong decisions (handing out a reserved core, killing worlds by lowering `memory.max`), so those get property tests and tests in a real guest.

## Limits known before starting

There is no GPU here. GPU discovery is tested on fixture directories only, and **real NCCL starvation is not measured**.
