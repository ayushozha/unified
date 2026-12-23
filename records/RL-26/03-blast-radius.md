# RL-26 · Blast radius

## What changed

- New crate `wlk-failure-bank`: a bounded archive of snapshots with prioritized sampling, importance weights, priority updates and eviction.
- A test-only module, `failure_bank`, in the OmniWorld engine, and the driver `benchmarks/wlk/failure_bank.py`.
- One workspace member line, two README rows and lockfile entries. No engine file changed and no new third-party crate was added to a lockfile.

## Who is affected

Nobody until a trainer uses the bank.

## Measured cost

Apple M3 Max, shared with other builds (1-minute load 72 before and 48 after). Times are p50 / p95 / p99. The timer step is about 42 ns, so values of 41 or 42 ns mean "at or below one step".

| One operation | Entries | Failure bank | Uniform | O(n) weighted scan |
| --- | ---: | ---: | ---: | ---: |
| Draw 1 | 1,000 | 125 / 250 / 292 ns | 42 / 83 / 84 ns | 333 / 625 / 667 ns |
| Draw 1 | 100,000 | 250 / 458 / 875 ns | 84 / 250 / 292 ns | 39 / 78 / 116 µs |
| Draw 1 | 1,000,000 | 541 / 1,458 / 1,791 ns | 250 / 333 / 375 ns | 402 / 833 / 3,988 µs |
| Draw 64 | 1,000,000 | 19.8 / 22.3 / 25.0 µs | 1.2 / 1.5 / 1.8 µs | 24 / 79 / 123 ms (151 samples) |
| Insert and evict | 1,000,000 | 833 / 1,041 / 1,208 ns | 42 / 42 / 42 ns | 42 / 42 / 84 ns |
| Update | 1,000,000 | 708 / 917 / 1,333 ns | 83 / 125 / 208 ns | 42 / 84 / 166 ns |

The bank is slower than uniform sampling at every size, and slower than the scan for inserts and updates. It uses about 365 MB for a million entries against 67 MB, because it also keeps digests, ids and the tree. It wins only on weighted draws.

| Start an episode (999 warm samples) | Time alone | Including the next turn |
| --- | ---: | ---: |
| Sample and restore from the bank | 0.099 / 0.137 / 0.186 ms | 0.82 / 1.13 / 1.56 ms |
| Fresh reset to the opening state | 1.10 / 1.52 / 1.84 ms | 1.62 / 2.88 / 14.04 ms |
| Fresh reset, then replay to the same hard state | 2.80 / 4.49 / 5.86 ms | 2.81 / 4.22 / 4.74 ms |

The right-hand column is the fair one. A copy-on-write restore defers work to the first page faults, so the gain at p50 shrinks from 11x to 2.0x against a reset, and is 3.4x against replaying. The replay numbers with and without the next turn come from separate processes and are the same within noise.

## Memory

64 banked CPython states were charged 1,571 MB, the full size of each. Pages that differ from the clean state add up to 140 MB, or 2.2 MB per state, so a full-size charge overstates the real cost about 11 times. Process counters do not settle it: footprint grew 1,566 MB when the bank held the mapping that had been hashed, and 2 MB when it held a fresh fork. Darwin counts a shared page once per mapping that has read it. In the memory rows, `after_drop` is about 27 to 30 MB above `empty` because the page comparison itself reads the clean state.

## Edge cases found

- **EC-460:** snapshots move between workers only if the workers share one `Module`.
- **EC-461:** hash, then bank a fresh fork.
- **EC-462:** charge function tables as well as memory. The first benchmark run failed its own memory check because of this. The charge was fixed, not the check.
- **EC-463:** an evicted snapshot stays alive while a worker holds it.
- **EC-464:** importance weights must be used, or training is biased toward banked states.

## Not covered here

Learning gains, Linux, contention between many sampling threads, persistence of the bank across restarts, and a Python binding.

## Revert

`git revert -m 1 <merge_sha>`.
