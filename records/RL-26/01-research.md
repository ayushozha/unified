# RL-26 · Research: a failure bank of hard mid-episode snapshots

## Problem

An RL trainer usually starts every episode from the opening state. Most of the time then goes to easy early turns, and the states where the policy fails are reached rarely. RL-26 asks for a bank of hard mid-episode snapshots that later episodes can start from. The register names the gap: "Implement prioritized snapshot replay sampler."

## What I searched

`git grep` for `snapshot_pool`, `SnapshotPool`, `state_digest`, `retry_group`, `prioritized`, `sum tree`, `failure bank`, `hard state`, plus `knowledge-base/index/crates.md`, the crates in `vendor/wasmer-next/wlk/crates/` and the engine's `lib/engine/src/entities/`.

| Existing piece | What it does | Used here |
| --- | --- | --- |
| `wasmer_engine::WorldSlot<C>` and `WorldExecutor::{checkpoint_slot, mount_slot}` (`lib/engine/src/entities/world_slot.rs`) | A copy-on-write snapshot of a paused world, and its restore onto a warm executor | Yes. This is the snapshot the bank holds in the end-to-end test |
| `compute_slot_memory_group_digest`, `compute_world_state_digest` (`world_checkpoint.rs`) | BLAKE3 digest over memory, globals, tables and embedder context | Yes. This is the key in the bank |
| `WorldCheckpointArchive`, `IncrementalWorldDelta` (same file) | On-disk snapshot formats | Not changed. A bank can hold either type because it is generic |
| `CowSnapshotPool` (`lib/vm/src/cow_memory/pool.rs`, RT-03) | A fixed ring of memory mappings for short-lived captures | Not suitable as the store: it has no priority or metadata, and a held snapshot keeps its slot busy. It can still supply the memory of a banked `WorldSlot` through `checkpoint_slot_in` |
| `wlk_checkpoint::Fleet` | A barrier checkpoint for a group of worlds | Different job |
| `incident.rs::Worker` save slots, `incident_rollout.py`, `retry_groups.py`, `tree_training.py` (RL-13) | Eleven numbered save slots inside one group. They are cleared when the next incident opens | Different lifetime. They fork inside an episode. The bank keeps states across episodes |

There was no prioritized sampler, sum tree or cross-episode archive anywhere in the tree.

## References followed

- Schaul et al., "Prioritized Experience Replay" (arXiv:1511.05952), proportional variant: `P(i) = p_i^alpha / sum`, with `p_i = priority + epsilon`, stratified minibatches, and importance weights `(N * P(i))^-beta` divided by the largest weight.
- OpenAI Baselines `PrioritizedReplayBuffer`, the widely copied implementation: a sum segment tree to sample and a min segment tree to find the largest weight.
- Ecoffet et al., "Go-Explore" (arXiv:1901.10995): keep an archive of states, return to one by restoring it, then explore from there. One archive entry per distinct state.

These were followed from knowledge. No paper or repository was downloaded, and no published number is quoted as a measurement.

## Design

A new crate, `wlk-failure-bank`, with one main type, `FailureBank<S>`.

- **Generic over the snapshot.** WLK crates do not depend on the engine, and the bank never looks inside a snapshot. The caller gives the digest and the byte charge. No new snapshot format.
- **One tree.** Each node stores the sum and the minimum of its children. The sum drives sampling. The minimum gives both the eviction victim and the largest importance weight, so a second tree is not needed. Parents are recomputed from their children on every write, so rounding errors do not build up as they do with a running difference.
- **Weights simplify.** `(N * P(i))^-beta / max` equals `(p_min / p_i)^beta`.
- **Limits.** Entry capacity and a byte budget. The victim is either the lowest priority (ties: oldest) or the oldest. In lowest-priority mode, a newcomer that ranks below everything it would displace is refused and nothing is lost.
- **Same digest twice.** The state is kept once and its priority can only go up.
- **Determinism.** `sample` takes a seed and holds no random state. The same sequence of bank operations and the same seed give the same batch.
- **Bytes.** Every stored snapshot carries its charge and returns it on drop. `banked_bytes` is what the budget limits. `live_bytes` also counts evicted snapshots that a worker still holds, so a leaked handle is visible.
- **Threads.** One mutex. Evicted snapshots are dropped after the lock is released, because unmapping a large memory is slow.

Dependencies: `fastrand` and `thiserror`, both already in `wlk/Cargo.lock`.

## Options rejected

1. **Put it in `wasmer-engine`.** Those are shared files, and the bank does not need engine internals.
2. **Rejection sampling or an O(n) scan.** Simple, but slow with a skewed or large bank. The O(n) scan is kept in the benchmark as the comparison.
3. **Rank-based prioritization.** It needs a sorted structure and the paper reports similar results. Not needed now.
4. **A lock-free tree.** More risk for an operation that takes microseconds beside episodes that take milliseconds.

## Expected blast radius

Low. A new crate, a workspace member line, a test-only module in `benchmarks/omniworld/engine` and lockfile lines for the crate. No engine file changes. Main risks: snapshots kept alive after eviction, a byte charge set too low by the caller, and training bias if the importance weights are ignored.

## Plan to prove it

Unit tests for frequencies, weights, seeds, limits, updates and threads. One end-to-end test on the OmniWorld CPython and SQLite world: run episodes, bank snapshots from failing ones, sample, restore, compare the digest and continue the episode. Benchmarks at 1,000, 100,000 and 1,000,000 entries against uniform sampling and an O(n) weighted scan, and restore-from-bank against a fresh reset.

## Found while building

- A `WorldSlot` mounts only on an executor that holds the same compiled `Module` value. Two workers that each loaded the same CPython file could not exchange snapshots. Workers that share a bank must share one `Engine` and `Module` (EC-460).
- Hashing a snapshot reads every page, and Darwin then counts the shared pages again for that mapping. The bank should hold a fresh fork of the hashed snapshot (EC-461).
- The first byte charge left out the function tables. The benchmark's own check failed, with footprint growth 0.2% above the charge, and the tables were added (EC-462).
