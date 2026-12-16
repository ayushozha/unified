# Memory and latency of live fitted branches

The largest run held one parent and 16 independently changed children.
The process used **1,238.32 MiB physical footprint and 1,309.30 MiB RSS**.
After subtracting the single parent, each active branch added 48.33 MiB
of footprint and 48.26 MiB of RSS on average. This was a bounded local
test on an Apple M3 Max with 64 GiB of memory. It does not establish
the machine's capacity.

Each guest has 179 loaded extensions, two fitted estimators, a scaler,
a rolling 25,000-row frame, a paused stream, an open transaction with
six tables and a guest file. The [lighter SQL workload](LiveLoad.md)
has a different memory cost.

## Holding multiple children

Each row uses a fresh process. Both numbers in a cell are MiB, with
physical footprint first and resident set size (RSS) second. Measurements
include the runtime, parent and loaded libraries.

| Children | Parent alone | Fresh children | After clean checks | After updates | Restored | Handles dropped | Store reclaimed |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 4 | 464.53 / 536.56 | 543.00 / 614.98 | 593.66 / 665.41 | 665.13 / 736.88 | 593.70 / 665.45 | 595.50 / 667.25 | 483.81 / 605.45 |
| 8 | 465.45 / 537.47 | 608.50 / 680.42 | 709.41 / 780.86 | 852.41 / 923.86 | 709.49 / 780.94 | 711.24 / 782.69 | 572.11 / 694.55 |
| 16 | 465.09 / 537.13 | 751.03 / 822.86 | 952.30 / 1,023.28 | 1,238.32 / 1,309.30 | 952.52 / 1,023.50 | 890.94 / 1,007.28 | 656.14 / 865.33 |

At width 16, the increase per fresh child was 17.87 / 17.86 MiB.
Checking the digest also runs Python and touches memory. At that point
the increase was 30.45 / 30.39 MiB per child. The final increase to
48.33 / 48.26 MiB includes both the update and its state check.

The worker recovered the same 180 instances, 49,518 live objects and
48,151 table elements after each run. Dropping and reclaiming all
children took 201 ms for four, 549 ms for eight and **2,583 ms for 16**.
The allocator retained memory after the live counts fell. A process
can have spare slots and still consume more memory than at startup.

## Latency

Times are in milliseconds. Each width test timed one fork, update,
clean restore and dirty restore per child. The restore summaries exclude
the first restore of each kind in each process. Validation sits outside
the timers. Each update advances 500 rows, writes a file, creates a
savepoint and records a charge.

| Operation | Samples | p50 | p95 | p99 |
| --- | ---: | ---: | ---: | ---: |
| Fork a fresh child | 28 | 32.478 | 43.151 | 44.145 |
| Update a child | 28 | 25.010 | 30.160 | 30.630 |
| Restore a fresh child | 25 | 0.727 | 0.963 | 0.985 |
| Restore a changed child | 25 | 1.802 | 2.388 | 2.529 |
| Save a nested parent | 36 | 1.795 | 2.534 | 2.554 |
| Fork from a nested parent | 36 | 32.097 | 55.296 | 63.168 |
| Restore a nested parent | 36 | 2.240 | 6.495 | 13.802 |

The p99 values are sample maxima here. The nested medians exceed the
design targets of 0.090 ms to save and 0.040 ms to restore. Reusing a
restored child avoids the measured cost of a fresh fork. A service that
retains children also needs to budget the memory above.

## Integrity and limits

One worker ran depths 8, 12 and 16 in succession. All 36 saved parent
digests matched, as did all 36 repeated updates. The restored savepoints
accepted rollback. At each width, every changed child had a different
digest and retained it until rewind. All 28 children recovered the
parent digest. No branch depended on restoring SQL alone.

The width runs used a 1 GiB check on observed process growth. The host
reported zero swap-outs across these runs. It also reported 10,227 page
compressions during the eight-child run and 342,822 during the nested
test. Those counts include other applications. Compression and cached
allocations can change both sets of readings. The experiment cannot
establish an uncompressed saturation limit.

## Reproduce

Prepare the [verified WASIX image](ChronoLab.md) and run this from the
repository root with the fixture directory set.

```sh
python3 -B benchmarks/wlk/chrono_density.py
```

The [raw record](../../records/CHK-10a/02-experiment-and-benchmark.json)
includes each timing, parent digest, memory sample, and system page event.
