# RL-26 · Start episodes from banked hard states

`wlk_failure_bank::FailureBank<S>` keeps snapshots of hard mid-episode states under an entry limit and a byte budget, and samples them by priority (Prioritized Experience Replay, proportional variant). It works with any owned snapshot, such as `WorldSlot`. The caller supplies the digest, byte charge and priority. `sample(count, beta, seed)` is repeatable, and `update_priority` returns `false` if the entry has been evicted.

- Workers that share a bank must share one `Engine` and `Module`, or the restore is refused.
- After hashing a snapshot, bank a fresh `fork_cow()` of it. Hashing maps every page, and Darwin counts shared pages once per mapping.
- Charge memory, function tables and encoded context. Drop samples after restoring, because a held sample keeps evicted memory alive.
- Compare restores with resets including the next turn. Copy-on-write moves cost into the first page faults.

[Measured results](../../records/RL-26/02-experiment-and-benchmark.json), on a contended M3 Max. Restoring a CPython state and taking one turn took 0.82 ms at p50, against 1.62 ms from a fresh reset and 2.81 ms by replaying to that state. One draw from a million entries took 541 ns at p50, against 250 ns uniform and 402 µs for a linear weighted scan. No learning gain has been measured.
