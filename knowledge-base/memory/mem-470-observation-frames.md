# RL-27 · Read images and audio from guest memory in place

A guest writes a 160-byte header and a payload in its memory, then returns the header's address as its ordinary `i32` observation. `wlk_observation_frames::Frame::read(snapshot.memory(), address)` checks the header and borrows the payload. The step API did not change. Tensor fields follow DLPack's `DLTensor`, with an offset in place of the pointer.

[Measured results](../../records/RL-27/02-experiment-and-benchmark.json), taken on a contended machine with load averages from 48 to 116.

## Facts

- The guest-to-host path was already zero copy. `Snapshot::memory()` lends an immutable copy-on-write checkpoint, so only the format and its checks were missing. ENG-19 host views serve the other direction.
- Handing over a 1080p frame took 2.8 µs at p50 with a view, 466 µs with a byte copy and 9.3 ms through base64 JSON. Including one full read, the times were 323 µs, 557 µs and 9.4 ms. A view defers its page faults to the first read.
- For 84x84x4 frames the gain nearly disappears once the bytes are read: 1.9 µs against 2.4 µs at p50, and the view was slower at p99.
- Most of a world step is not transport. In an eight-lane 84x84x4 pool, a vector step took 148 µs. Gymnasium's in-process `SyncVectorEnv` took 29 µs and its shared-memory `AsyncVectorEnv` took 124 µs for the same screens.

## Traps

- Overlapping strides let a tiny payload claim a terabyte. They are refused (EC-470).
- Each view pins a checkpoint. Copy into a batch, then drop the views (EC-473).
- Build the Python extension with maturin. Plain `cargo build` links one specific Python, and importing it from another version crashes.
