# CTL-01 · One world, one lifecycle

`wlk-world-lifecycle` defines the world resource with no engine dependency: `WorldId`, `WorldState` (`ready`, `running`, `hibernated`, `migrating`, `failed`, `deleted`), the legal moves in `WorldState::next`, and the versioned `WorldRecord` that a store or control API keeps. `wasmer-world-lifecycle` (`lib/sdk/world-lifecycle`) drives a real engine world through it.

- There are two crates because WLK may not depend on the engine, not even through an optional feature (`wlk/scripts/check-engine-free.py`).
- Checkpoint, fork and hibernate need a world at rest. Delete is refused while a world runs.
- Check, do the engine work, then apply. Failed work leaves the state unchanged.
- Migrate is defined (from `hibernated`) but returns `Unimplemented`: nothing moves a world between hosts yet.
- Ids must be unique, and one owner must hold each world. Both are the store's job (`CTL-04`).
- The SDKs and benchmarks still drive worlds their own way.

[Measured results](../../records/CTL-01/02-experiment-and-benchmark.json). Edge cases: EC-400 to EC-406.
