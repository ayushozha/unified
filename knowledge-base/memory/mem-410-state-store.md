# CTL-04 · Keep shared state and ownership in one store

`wlk_state_store::StateStore` holds opaque bytes under a kind and a name. Use it for world records, checkpoint indexes and ownership instead of a new file format.

- Every write names the version it replaces. There is no blind write.
- Take a lease on a key before you act as its owner, and pass the lease to `commit`. The store refuses a stale owner, and refuses anyone who writes a leased key without the lease.
- The fencing token protects only what goes through the store. Anything else an owner writes, such as a checkpoint image in object storage, must check the token itself.
- `InDoubt` means the change may have happened. Read the state back; do not assume either way.
- Renewing a lease costs no disk write. After a restart every lease gets its full time again.

`DurableStore` is one process on one machine. A distributed implementation does not exist yet.

[Measured results](../../records/CTL-04/02-experiment-and-benchmark.json), on a heavily loaded machine: a durable write took 4.87 ms at p50, against 4.67 ms for SQLite and 4.24 ms for a bare append and `F_FULLFSYNC`. Eight threads made 822 durable writes per second, against 194 for SQLite. A read took 0.29 µs, against 2.7 µs.

When you benchmark SQLite on macOS, do not use the system library for durable writes. With `PRAGMA fullfsync=ON` it issues `F_BARRIERFSYNC`, which does not wait for the device and looked about seven times faster in a trial run (EC-415).
