# Repeated Linux snapshots of live Python worlds

In the paired comparison, two workers each manage 16 worlds. Every turn restores a private branch, runs a Python action with an open SQLite transaction and saves the result. Each world takes three turns before its final state is checked against the reference. Eight different action sequences must produce eight distinct final fingerprints. A separate host interpreter verifies their combined digest.

On Linux, a paused private view of an immutable file can retain just the changed pages on a new mapping. A save reads the existing page map and copies the changed ranges, including zeroes. Rewind on the same origin discards the old private pages before applying the requested changes. This never replaces a published base pointer. A writable pointer permanently invalidates the short list of changes. Unrelated files, size changes, unavailable page information, too many runs and private scrubbing use ordinary fallback paths.

The first attempt shared a 64-range limit with selective rewinds. A live action changed 217 or 227 pages in 121 or 123 ranges in two observed branches. Each save therefore created another complete file. The revised save path has its own 4 KiB range budget, enough for 256 ranges on these 64-bit targets. The reset limit stays at 64 system calls. A boundary test compares every byte at the range limit, then checks that one additional range falls back to a complete snapshot.

## Measurements

The order was original, changed, changed, original. Each trial used a fresh Linux ARM64 virtual machine with two CPUs and 2,560 MiB. The table reports the median of two trial medians and the larger of the two p95 values, each calculated from 96 observations. The histogram needs at least 100 samples for p99, which is available at larger sizes. Throughput counts the full turn loops including step checks. Final database verification and guest startup happen outside those loops.

| Metric | Original | Changed |
|---|---:|---:|
| Verified turns per second | 210.12 | 2551.11 |
| Restore median / slower p95, µs | 4131.84 / 5206.02 | 201.60 / 274.94 |
| Step median / slower p95, µs | 394.88 / 898.56 | 240.57 / 678.91 |
| Save median / slower p95, µs | 6178.81 / 6909.95 | 228.61 / 314.62 |
| Complete median / slower p95, µs | 10682.37 / 12304.38 | 697.34 / 953.86 |
| Open image files after three saves, both trials | 34 / 34 | 2 / 2 |
| Extra backing and anonymous memory per active world, MiB | 8.69 | 0.95 |
| Extra process PSS per active world, MiB | 1.45 | 0.95 |
| Final process PSS per trial, MiB | 455.08 / 455.23 | 439.88 / 441.58 |
| Host swap-outs per trial | 0 / 0 | 0 / 0 |

A snapshot file can hold data even when a process has no resident mapping to those pages. The storage estimate adds anonymous proportional set size (PSS) to allocated blocks in all open snapshot files, counted once per device and inode. It subtracts the two-worker baseline before dividing by the world count. It excludes page tables, other file mappings and any host overhead. RSS counts each resident mapping and can count a shared page many times.

## Larger active sets

One trial per size with the same worker count and actions. The script stops before the next size when observed per-world storage predicts over 1,400 MiB of extra use in a 2,560 MiB guest.

| Worlds | Turns | Verified turns/s | Median / p99, ms | Storage per world, KiB | Linux PSS / RSS, MiB |
|---:|---:|---:|---:|---:|---:|
| 256 | 768 | 2825.33 | 0.67 / 1.13 | 919.53 | 638.83 / 645.06 |
| 1024 | 3072 | 2562.98 | 0.73 / 1.13 | 914.25 | 1310.05 / 1316.28 |

## Reproduction

Build the release test binary for `wasmer8-omniworld` on `aarch64-unknown-linux-gnu` from `90f804e1edb1045a92b93b6b6d796faade96c7c1` and preserve it outside Cargo's output directory. Set `UNIFIED_LINUX_REFERENCE` to its absolute path. Build the candidate using a separate or clean target directory. Use the same Python WASIX fixtures, Hypervisor-enabled QEMU executable, Linux kernel and base initrd as the [Linux fork test](../wlk/linux_python_forks.py). Set `UNIFIED_OMNI_FIXTURES`, `UNIFIED_QEMU`, `UNIFIED_LINUX_KERNEL`, `UNIFIED_LINUX_INITRD` and, when needed, `UNIFIED_QEMU_LIBS`.

Run `python3 -B benchmarks/wlk/linux_live_snapshots.py` on the Mac host. The [saved experiment](../../records/CHK-12c/02-experiment-and-benchmark.json) includes the executable hashes, phase latencies, memory samples and system-wide page activity. Physical Linux startup and rewind still need separate measurements on x86-64 and ARM64.
