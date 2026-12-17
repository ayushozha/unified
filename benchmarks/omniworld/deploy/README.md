# Single-task ChronoLab worker

Stage an offline bundle on a trusted build host. The Linux target needs the nightly Rust toolchain with its standard library and a suitable C compiler and linker. The verification step uses llvm-readelf or readelf. Set UNIFIED_OMNI_FIXTURES to the verified directory holding the WASIX Python 3.13 module, its root filesystem, the testing wheels and the ChronoLab wheels. See [the launcher](slurm.sh) and [Apptainer recipe](Apptainer.def).

From this directory, select the target for the compute node. The output path must be new. The build can use a preloaded Cargo cache with CARGO_NET_OFFLINE=true.

~~~sh
python3 static_worker.py aarch64-unknown-linux-gnu /shared/worker-arm64
python3 static_worker.py x86_64-unknown-linux-gnu /shared/worker-x86_64
~~~

The manifest includes the target and every bundled file's SHA-256 digest. Authenticate the manifest separately and check the digests after transfer. Keep each bundle read-only for job users. Never accept compiled caches or native extensions from the caller.

## Run in an allocation

Use a single task with stdin available and an absolute path visible on the worker. Allocate CPU and memory with Slurm. SLURM_CPUS_PER_TASK controls the number of Rayon threads and defaults to one. Executing the image also requires Apptainer on both the submitting and compute nodes. Build the image in the bundle directory.

~~~sh
cd /shared/worker-arm64
apptainer build /shared/worker.sif Apptainer.def
./slurm.sh < /shared/requests.jsonl > /shared/direct.jsonl
./slurm.sh /shared/worker.sif < /shared/requests.jsonl > /shared/container.jsonl
~~~

Allow one client per stream. The first JSON object announces readiness and the maximum line size. Send one operation per line and check each response. Pipe mode allows a client to recover after a refused operation. Always check the final score before accepting a result. The launcher starts a fresh compilation cache under /tmp for each process. Both the active world and its verifier reuse that cache. Normal shutdown removes it. A killed process may need scheduler cleanup.

Use a writable local /tmp on the compute node and allow space for the compiler. In the first container trial the default temporary mount filled during serialization. The launcher now creates a separate owner-only directory **inside each Slurm task** and supplies it through [Apptainer's workdir option](https://apptainer.org/docs/user/main/cli/apptainer_exec.html). It removes that directory after success or failure. The stage host and compute host can have different local disks. Do not share a cached native executable across trust boundaries.

## Local verification

Both GNU targets passed static ELF inspection. In a disposable ARM64 Linux VM, the Slurm controller and compute daemon ran the worker as a regular user, first directly and then through Apptainer. Each run accepted all four commands, scored 2/2 and finished with no retained snapshots. Both produced the same digest over the opening observation, turns and grade, `125b611a6a2cc81eb738d00696f028c09bb7d6d74cb2a8aede721b4aac97318f`.

| Linux worker | Initial PSS / RSS MiB | Final PSS / RSS MiB |
| --- | ---: | ---: |
| bare | 1350.94 / 1433.63 | 1606.87 / 1693.41 |
| apptainer | 1467.48 / 1549.61 | 1719.90 / 1805.99 |

PSS divides each shared page among the processes using it. RSS counts all resident pages mapped into the process. These single observations exclude virtual machine and scheduler overhead.

| Cache | Ready p50 ms | Turn p50 ms | p95 ms | p99 ms | Turns/s | Live physical / RSS MiB | Scratch MiB by run |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Warm | 10907.80 | 23.81 | 45.63 | 46.11 | 33.86 | 900.14 / 1037.64 | Reused |
| Private | 29836.97 | 27.48 | 48.56 | 57.99 | 32.3 | 1145.78 / 1076.37 | 376.10 / 376.10 |

[Four macOS ARM64 startup runs](../../../records/INF-02a/02-experiment-and-benchmark.json) isolate the cost of compiling privately. Each worker handled eight restorations and 32 successful commands. Warm timing excludes the first command per process, restoration and scoring. Each cache setting has two startup samples and 62 warm commands. The table excludes scheduler wait and container startup. RSS is resident memory. The physical footprint is the macOS process accounting figure.
