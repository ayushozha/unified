# CTL-04 · Blast radius

## What changed

- New crate `wlk-state-store`: the `StateStore` trait and `DurableStore`, a single-node store in one directory.
- `wlk_record::ledger::sync` and `sync_parent` are now public, so there is one copy of the flush code. The ledger behaves as before.
- The WLK workspace and its lockfile gain the new crate. No third-party dependency was added there. The benchmark is a separate package, so SQLite stays out of the runtime's lockfiles.

## Who is affected

Nobody yet. No existing crate depends on the store. World records (CTL-01), checkpoint indexes and schedulers still have to move onto it.

## Measured cost

Apple M3 Max, five rounds, median of the rounds. The machine was heavily loaded by other builds (1-minute load 206 to 300 on 16 cores), so compare columns, not machines. Times are p50 / p95 / p99.

| Operation | State store | SQLite (WAL) | Bare append and flush |
| --- | --- | --- | --- |
| Write, full flush | 4.87 / 6.59 / 9.96 ms | 4.67 / 6.97 / 9.25 ms | 4.24 / 5.30 / 7.75 ms |
| Write, plain fsync | 34 / 59 / 97 µs | 41 / 69 / 136 µs | 29 / 51 / 85 µs |
| Write, no flush | 4.3 / 8.7 / 13.5 µs | 9.4 / 11.4 / 20.0 µs | 2.1 / 5.3 / 7.5 µs |
| Read | 0.29 / 0.79 / 1.08 µs | 2.7 / 3.4 / 5.8 µs | - |
| Renew a lease, full flush | 0.08 / 0.25 / 0.38 µs | 4.56 / 5.29 / 6.38 ms | - |
| Acquire a lease, full flush | 4.34 / 7.56 / 8.27 ms | 4.49 / 8.09 / 10.07 ms | - |
| 8 threads, full flush, writes per second | 822 | 194 | - |
| 8 threads, plain fsync, writes per second | 57,309 | 16,461 | - |

Where the store is not better:

- **One durable write is not faster than SQLite.** The device flush is nearly all of the time. The difference at p50 is within the spread between rounds.
- **With eight threads the median write takes longer**: 9.3 ms against 4.4 ms, because a write often waits for the flush in progress and then for its own. SQLite's throughput is lower because a few of its writers wait far longer: its slowest write took 9.7 s, the store's 29 ms (medians of the slowest per round).
- **With eight threads and no flush, p99 is worse**: 848 µs against 26 µs.
- **It uses more memory**: 14.5 MB physical footprint and 15.2 MB RSS against 6.8 MB and 8.9 MB, for 10,000 records of 256 bytes. All records stay in memory.
- **It opens more slowly**: 17 ms against 1.5 ms with 10,000 records, and 140 ms with 100,000.
- **Compaction pauses commits.** With 100,000 records the slowest commit took 53 ms under full flush (median of five runs).

Renewals are fast because they are not written to disk. This is by design (EC-412), and SQLite could be used the same way with leases kept outside the database.

## Edge cases found

EC-410 to EC-416 in the register. The most important ones:

- **EC-410:** some damage to the last commit cannot be told from a crash.
- **EC-413:** the store fences only its own keys. Outside systems must check the token.
- **EC-415:** macOS's own SQLite does not do a full flush when asked. The first benchmark build used it and was changed before the recorded run.

## Not run

- Linux and Windows. Only macOS on arm64 was built and tested.
- Real power loss. The tests kill processes and damage files instead.
- SIGKILL never cut a write short on this Mac (0 of 25). A process killed by the kernel inside a write, and a log cut at every byte, cover that case.
- etcd and FoundationDB, which are not installed here.
- `cargo clippy` for `wlk-record` with all test targets: it stops on an existing error in `wlk-vnet`, which this change does not touch. The library with the `ledger` feature passes.

## Revert

`git revert -m 1 <merge_sha>`. The revert itself was not rehearsed.
