# Share sealed Linux heap images

A compact snapshot can create a sealed anonymous memory file under Linux. The initial capture pays to copy nonzero blocks. New branches privately map the file in fresh reservations, with guard space intact. The first write acquires a private page. A branch returning to the same unchanged image discards its private changes. The next access fetches the original bytes.

Raw pointer exposure permanently disqualifies a view from acting as an unchanged source. A different image, an unavailable kernel operation or an unsupported platform retains the existing safe fallback. The code never replaces an already published reservation with a fixed mapping. Keep the guest paused and hold exclusive ownership during a rewind.

## Run from macOS ARM64

Use nightly Rust with the `aarch64-unknown-linux-gnu` target, a compatible GNU cross-linker and C toolchain, and an ARM64 Linux kernel with procfs and the matching GNU dynamic loader and libraries. Configure the Cargo target linker and C compiler for your sysroot. Supply an uncompressed newc archive ending on a record boundary with static `/bin/busybox`, proc and device directories, a console and library dependencies. The runner copies the archive and appends an init script and release test binary. It uses Apple's hypervisor with no network or mounted host paths.

```sh
export UNIFIED_QEMU=/path/to/qemu-system-aarch64
export UNIFIED_LINUX_KERNEL=/path/to/vmlinuz
export UNIFIED_LINUX_INITRD=/path/to/base.cpio
# Set UNIFIED_QEMU_LIBS if the host QEMU libraries are outside the standard loader path.
python3 -B benchmarks/wlk/linux_images.py
```

## Local measurement

Four Linux guests, each with two virtual CPUs and 1 GiB, ran sequentially in A, B, B, A order. Each loaded a 4 MiB parent and 32 branches. Every branch had all its pages read and three pages changed before the live memory sample. The runner checked every branch and its parent using SHA-256. Each guest then measured 10,001 sparse cycles and 1,001 cycles with one read per page. The warm sparse figures exclude the first cycle. Timing excludes guest boot, digest computation and serial reporting.

| Metric | Byte copy | Private image |
|---|---:|---:|
| Capture, ms | 0.31 | 0.51 |
| Create branch, µs | 559.83 / 680.25 / 691.96 | 6.00 / 12.33 / 23.88 |
| Reset only, µs | 70.50 / 87.25 / 98.63 | 2.21 / 2.96 / 4.88 |
| Write, reset and check, µs | 70.75 / 87.54 / 98.88 | 6.17 / 9.63 / 12.67 |
| Also read every page, µs | 69.13 / 99.54 / 153.79 | 68.38 / 77.38 / 91.58 |
| Warm sparse steps/s | 13254.97 | 151255.74 |
| Full walks/s | 12859.19 | 14410.13 |
| Linux RSS, MiB | 134.52 / 134.52 | 134.52 / 134.52 |
| Linux PSS, MiB | 134.52 / 134.52 | 6.89 / 6.89 |
| Linux private dirty pages, MiB | 134.52 / 134.52 | 2.90 / 2.90 |
| Mac physical footprint / RSS, MiB | 527.02 / 555.74 | 407.01 / 435.77 |
| Host swap-outs | 0 / 0 | 0 / 0 |

Times in µs show p50 / p95 / p99. Capture shows the median of two runs. Linux counters and host swap-outs show both runs separately. RSS counts resident mappings, including pages mapped more than once. Proportional set size (PSS) divides a shared page across its mappings. Use PSS to assess the cost of these 32 branches. The Mac readings are medians for the full QEMU process. System-wide swap activity can come from other programs.

The median sparse cycle changed by -91.28% and the full walk changed by -1.08%. A short reset can defer page faults to the next turn. These [measurements](../../records/CHK-12a/02-experiment-and-benchmark.json) cover heap operations on virtualized ARM Linux. They do not establish a complete Python turn time or physical x86-64 performance.
