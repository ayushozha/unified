# CTL-01 · Research: one world, one lifecycle

## Problem

`CTL-01` asks for one object, the world, with one lifecycle (create, run, fork, checkpoint, hibernate, migrate, delete) that every market uses. The engine can do almost all of this today, but it offers separate calls with no shared notion of state. Nothing says that a hibernated world cannot be run, or that a deleted world cannot be woken. Each caller keeps its own private rules, and there is no record a store could save.

## What exists (searched before writing code)

Searches: `git grep` for `WorldSlot`, `WorldCheckpoint`, `Hibernat`, `lifecycle` and `enum .*(State|Phase|Status)` over `vendor/` and `benchmarks/`, `knowledge-base/index/`, and every crate under `vendor/wasmer-next/wlk/crates/` and `vendor/wasmer-engine/lib/`.

| Lifecycle verb | Engine call today | File |
| --- | --- | --- |
| create | `WorldExecutor::new`, then `checkpoint_slot` | `vendor/wasmer-engine/lib/engine/src/entities/world_slot.rs` |
| run | `WorldExecutor::mount_slot` | same |
| pause (end a run) | `WorldExecutor::checkpoint_slot` | same |
| fork | `WorldSlot::share_snapshot_with` or `fork_cow_with` | same |
| checkpoint | `WorldSlot::save_checkpoint` | same, and `world_checkpoint.rs` |
| restore | `WorldCheckpointArchive::restore` | `world_checkpoint.rs` |
| hibernate | `WorldSlot::hibernate_to_file` | `world_hibernation.rs` (Unix only) |
| wake | `WorldSlot::wake_from_file` | same |
| migrate | **nothing** | — |
| delete | drop the slot and remove its files | — |

Related code that is not a world lifecycle:

- `vendor/wasmer-next/lib/sdk/world` (`wasmer-world`) has `World::{create, call, fork, snapshot, rewind, save, restore}`. It has no states, no identity, no hibernation and no record.
- `benchmarks/omniworld/engine` drives slots and executors by hand, in a different way for each benchmark.
- `wlk-checkpoint` is a barrier for checkpointing several paused environments together. It does not track one world over time.
- `wlk-record::ledger` has `EffectState` for side effects, not worlds.
- The other `State` and `Phase` enums found belong to tasks, sockets, downloads or browser code.

So there is no lifecycle type to extend.

## References followed

From general knowledge of these projects; no page was fetched for this record.

- **containerd tasks.** A small set of states, and an operation in the wrong state is refused with a typed "failed precondition" error. A running task must stop before it can be deleted. Copied: delete is refused while a world runs.
- **Firecracker.** A microVM must be paused before it can be snapshotted. Copied: checkpoint, fork and hibernate need a world at rest. This also matches the engine, where they work on a `WorldSlot`, not on a mounted executor.
- **Kubernetes.** `resourceVersion` changes on every write so that a store can refuse a stale one, and a failed pod carries a reason. Copied: `generation` and `reason`.

## Options compared

1. **Extend `wasmer-world`.** It depends on the engine, so the control API and the store would have to link a compiler to read a record. Also, this change must not move the SDKs. Rejected.
2. **One crate with an `engine` feature.** `wlk/README.md` says the WLK workspace may not depend on engine crates, and `wlk/scripts/check-engine-free.py` fails on any `wasmer*` dependency, optional ones included. Rejected.
3. **A core crate in WLK and a binding crate outside it (chosen).** `wlk-world-lifecycle` holds the model with no engine dependency. `wasmer-world-lifecycle` in `lib/sdk/world-lifecycle` drives a real engine world.

## Design

States: `Ready` (at rest, in memory), `Running` (mounted on an executor), `Hibernated` (only on disk), `Migrating`, `Failed` (live state lost), `Deleted`.

| Verb | From | To |
| --- | --- | --- |
| run | Ready | Running |
| pause | Running | Ready |
| checkpoint | Ready | Ready |
| fork | Ready | Ready (and a new Ready child) |
| hibernate | Ready | Hibernated |
| wake | Hibernated | Ready |
| restore | Ready, Failed | Ready |
| migrate | Hibernated | Migrating |
| complete migration | Migrating | Hibernated |
| fail | Ready, Running, Hibernated, Migrating | Failed |
| delete | Ready, Hibernated, Failed | Deleted |

- Create is the constructor, so it has no "from" state. Pause, wake, restore, fail and complete migration are the return paths the seven named verbs need.
- Migrate starts from `Hibernated` because the hibernation image is the only form of a world that already exists outside a process. The rule is defined, but the engine has nothing that moves a world, so applying it returns a typed `Unimplemented` error. No world can enter `Migrating` in this version.
- The record holds: format version, id, parent, state, generation, last checkpoint, hibernation image and failure reason. It is validated on every decode, through any serde format. JSON is the built-in encoding because `serde_json` is already in the WLK lockfile and the control API will need it.
- The caller supplies the id. Uniqueness belongs to the store (`CTL-04`).
- A driver checks a transition, does the engine work, and commits the transition only if the work succeeded. A failed engine call therefore leaves the state unchanged.
- A run is a guard object that borrows both the world and its executor, so a pause cannot capture a different executor. Dropping the guard (a trap, an early return, a panic) discards the run: the slot from before it is still there.

## Finding outside this change

`WorldCheckpointArchive::save_to_file` says it writes "atomically/cleanly" but calls `fs::write` on the final path, so a crash can leave a partial checkpoint over a good one. The engine file is shared, so it is not edited here. The binding writes a synced temporary file and renames it, as `wasmer-world` does already.

## Blast-radius hypothesis

- Two new crates. Existing code changes only in workspace member lists and lockfile entries for the new crates.
- The main risk is a wrong table, which the test over every state pair covers, or a record and an engine world that disagree after a failure, which the end-to-end tests cover.
- Expected cost: nanoseconds for a transition and about a microsecond for JSON, against tens of microseconds for a mount.
