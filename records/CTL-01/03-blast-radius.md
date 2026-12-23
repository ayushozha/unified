# CTL-01 · Blast radius

## What changed

- New crate `wlk-world-lifecycle`: the world's identity, states, legal moves, typed errors and versioned record. It has no engine dependency.
- New crate `wasmer-world-lifecycle` (`vendor/wasmer-next/lib/sdk/world-lifecycle`): drives a real engine world through that lifecycle.
- Both workspaces list the new crates. No engine file changed, and no third-party package was added.

## Who is affected

Nobody yet. No SDK, benchmark or service uses either crate.

## Measured cost

Median of three rounds on an Apple M3 Max, p50 / p95 / p99. The machine was heavily loaded by other builds (1-minute load 101 to 156 on 16 cores), so p95 and p99 mostly show that load.

| Work | Direct engine calls | Through the lifecycle |
| --- | --- | --- |
| Run one guest call and pause | 12.71 µs / 22.75 µs / 68.09 µs | 12.75 µs / 23.05 µs / 62.72 µs |
| Fork | 42 ns / 83 ns / 84 ns | 83 ns / 125 ns / 125 ns |
| Durable checkpoint | 11.64 ms / 15.88 ms / 20.77 ms | 11.85 ms / 18.76 ms / 22.76 ms |
| Durable hibernate, then wake | 14.23 ms / 17.40 ms / 22.68 ms | 14.25 ms / 18.06 ms / 21.09 ms |

A transition takes 4.65 ns, writing a 444-byte record as JSON 654 ns, and reading it 693 ns (p50 of batches of 1,000, per operation).

The fork difference is one tick of the clock used (42 ns), so it is only known to be small. In relative terms fork is the one operation where the lifecycle is visible.

## Edge cases found

EC-400 to EC-406. Two are open:

- **EC-400:** the engine's `WorldCheckpointArchive::save_to_file` is not atomic, although its comment says so. The binding avoids it. The engine still needs the fix.
- **EC-401:** a crash after hibernating a world, but before its new record is stored, loses the link to the image. The store (`CTL-04`) must settle the order of writes.

## Not covered

- Migration is defined but returns `Unimplemented`.
- The SDKs and benchmarks still drive worlds their own way.
- Worlds with side modules can be run only on an executor that already has them loaded. The binding does not call `mount_slot_with_loader`. This case was not tested.
- Embedder context is opaque bytes, so a live file system overlay has to be encoded by its owner.
- Only macOS arm64 with Cranelift and a small guest was tested. Host loss was simulated, not caused by a real kill.

## Revert

`git revert -m 1 <merge_sha>`. This was not rehearsed.
