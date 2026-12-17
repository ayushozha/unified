# Linux Python and SQLite forks

Wasm initialization runs before the world is restored. A start function can inspect memory, and data segments write to it. Each child must first present a blank heap. On Linux the pool obtains a [private mapping](LinuxImages.md) and zeroes ranges that contain saved data before instantiating any module. Sparse holes are already zero. The run list has a fixed limit and combines excess ranges into a tail. The view respects the child's visible length. When initialization finishes, reset the private writes before restoring globals, the table and the kernel. A separate real Wasm module records what its start function saw.

## Reproduce

Follow the [Linux guest setup](LinuxImages.md) and [stock Python setup](../wlk/omni_bytes.md). Point `UNIFIED_OMNI_FIXTURES` at the interpreter and matching root filesystem. Run `python3 -B benchmarks/wlk/linux_python_forks.py` from the root. The driver boots four fresh, offline 2.5 GiB ARM Linux guests under Apple's hypervisor. Each creates a fresh compiled cache. Both methods use the same module, store and world restore.

A separate check read the Linux process mappings with all eight branches live. The ordinary path had a single private mapping of the snapshot. The image path had nine private views of the same file, each covering the complete heap. These two runs are excluded from the timing table.

The [measurement](../../records/CHK-12b/02-experiment-and-benchmark.json) uses eight simultaneous branches of the same 23.31 MiB parent. After a byte-for-byte check, each branch takes a different action. Each guest rotates through another 5,001 resets and turns. Every observation must match a direct run and every digest must match native Python. The digest covers the SQLite dump, RNG state, generator, observation and two virtual files. Verification happens outside the timer. After dropping the children, the store must return to the original live instance count and the parent must retain its state.

| Metric | Blank allocation | Image-backed allocation |
|---|---:|---:|
| Cold startup including capture, s | 6.00 | 6.45 |
| Capture, ms | 4.45 | 4.53 |
| Fork, µs | 7286.04 / 13673.46 / 13673.46 | 7476.63 / 8499.71 / 8499.71 |
| World rewind, µs | 536.42 / 660.21 / 935.33 | 69.92 / 97.42 / 131.67 |
| Rewind and one Python turn, µs | 865.92 / 1106.54 / 1487.71 | 590.63 / 803.33 / 1032.50 |
| Warm cycles/s | 1106.5 | 1619.24 |
| Extra Linux PSS per standby branch, MiB | 34.23 | 10.94 |
| Extra Linux PSS per live branch, MiB | 34.23 | 12.47 |
| Linux start PSS / RSS, MiB | 368.67 / 368.68 and 367.51 / 367.52 | 388.81 / 388.82 and 389.24 / 389.25 |
| Linux standby PSS / RSS, MiB | 643.04 / 643.05 and 640.88 / 640.89 | 475.69 / 662.20 and 477.43 / 663.94 |
| Linux live PSS / RSS, MiB | 643.04 / 643.05 and 640.88 / 640.89 | 487.94 / 662.20 and 489.69 / 663.95 |
| Linux released PSS / RSS, MiB | 471.27 / 471.28 and 469.11 / 469.12 | 490.41 / 490.42 and 489.54 / 489.55 |
| Live host footprint / RSS, MiB | 1502.42 / 1530.65 | 1436.60 / 1445.63 |
| System swap-outs | 0 / 43660 | 8168 / 18932 |

The µs columns show p50 / p95 / p99. Other timings are medians. There are only 16 fork samples per method and 10,000 warm turns. Linux values show both trials. The extra proportional set size (PSS) per branch subtracts the process at the start and divides by eight. It includes the rest of the process's allocations during the trial. RSS can count a clean page multiple times. Host physical footprint and RSS cover the entire virtual machine. Swap activity includes unrelated processes.

Each live branch added 12.47 MiB of proportional memory with the image and 34.23 MiB with a blank allocation. Median rewind fell from 536.42 to 69.92 µs. The median fork took 7.48 ms compared with 7.29 ms for a blank allocation, and cold setup also took longer in this sample. The full Python rewind remains above 30 µs.

## What remains after dropping the branches

Run three additional guests. Each cycle forks eight children, takes eight different actions, checks the resulting states, drops all the children and checks the unchanged parent. The live object count and table usage must return to their starting values. Store capacity must stay fixed after the first group.

| Guest | Start | After 1 | After 8 | After 16 | After 32 | After trim | Live objects | Slot capacity |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| 1 | 362.38 | 452.37 | 459.25 | 459.29 | 459.32 | 208.53 | 20838 | 184110 |
| 2 | 347.36 | 437.37 | 444.26 | 444.28 | 444.30 | 226.07 | 20838 | 184110 |
| 3 | 362.45 | 453.14 | 460.04 | 460.05 | 460.08 | 208.42 | 20838 | 184110 |

Sizes are whole-process Linux PSS in MiB. The results include work unrelated to the children, such as compiling the interpreter. Only after the last cycle does this test ask glibc to [release unused allocator pages](https://man7.org/linux/man-pages/man3/malloc_trim.3.html). That can release allocations left over from setup too. The ordinary worker path does not call it. This short check does not establish a long-running memory limit.

Interpreter SHA-256 is `3fc48792e8f667333a6397fd9ce6961a5a76cd69160c5af6af074a32c0baf3f4`. The combined action trace is `ddf2dddbe244f00731ab9388f6cdc2c409b516a1334ef00ba3d8ebeaab8497d8`. Timing describes a hardware-virtualized Linux guest on this Mac. It cannot establish a production service target.
