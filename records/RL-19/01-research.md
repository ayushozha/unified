# RL-19 · Research: export recorded runs as Arrow and Parquet

## Problem

We can record runs, but only in formats that our own code reads. A trainer or a data notebook cannot open them. The register asks for one thing: "Export Arrow/Parquet trajectory & branch-tree archives."

## What was searched

`git grep -iE 'parquet|pyarrow|jsonl|trajector'` over the whole repo, every `Cargo.lock` for `arrow` and `parquet`, `knowledge-base/index/`, the crates under `vendor/wasmer-next/wlk/crates/` and `vendor/wasmer-next/lib/sdk/`, and `benchmarks/wlk/*.py`. No Arrow or Parquet writer exists, and neither crate is in any lockfile.

## What already records a run

| Recorder | Where | What it holds |
| --- | --- | --- |
| Episode JSON Lines | `lib/sdk/world/src/parity.rs::Record`, read by `Program::verify_parity` and `wasmer-rl verify-parity` | One episode per line: seed, first observation, then action, observation, reward and both stop flags for each step. Numbers only, 1 MiB per line. No time, digest or policy version. |
| WLKR tape | `wlk/crates/record/src/lib.rs::Recorder::step` | Opaque `input`, `output` and `delta` bytes per step, between syscall events, with a SHA-256 of the whole tape. |
| Live diagnostics | `wasmer_rl.trace`, `benchmarks/wlk/world_trace.py` | Python objects during the run. Nothing is saved. |
| Tree training | `benchmarks/omniworld/incident_rollout.py::Lane`, `benchmarks/wlk/tree_training.py` (RL-13a) | Lanes and shared prefixes, in Python memory only. `engine/src/rl.rs::CounterfactualNode` holds action values, also only in memory. |

So steps are already recorded in two formats. **The branch tree is not recorded anywhere.** `World::fork` and `World::snapshot` keep no parent link. The tree table therefore takes nodes from the code that makes the forks. It does not read an existing file, because there is none.

## Options compared

1. **Write Parquet from Python with PyArrow.** Rejected: it adds a Python dependency to a Rust path, and `python3.14` here has no `pyarrow`.
2. **A new recorder that writes Parquet live.** Rejected: it would duplicate the two recorders above.
3. **A Rust crate that converts existing recordings, and also accepts rows directly (chosen).** It lives in `vendor/wasmer-next/lib/sdk/replay-dataset`, not in `wlk/crates`. It needs `wlk-record` for tapes and, for its tests, the real `wasmer-world`. Only the outer workspace can see both, so only one lockfile changes.

## References followed

- The official Apache `arrow-rs` project: `parquet::arrow::ArrowWriter` and `arrow_ipc::writer::FileWriter`. One `write` then `flush` per batch gives one row group per batch.
- **LeRobot** column names for a frame table: `index`, `episode_index`, `frame_index`, `timestamp`, `observation.state`, `action`, `next.reward`, `next.done`. As in LeRobot, a row holds the observation *before* its action.
- **Gymnasium and Minari** for keeping `terminated` and `truncated` apart, and for keeping the last observation of an episode (Minari stores N+1 observations for N steps).

These names come from knowledge of the projects. LeRobot and Minari are not installed here, so their own loaders were not run.

## Dependencies

`arrow-array`, `arrow-ipc`, `arrow-schema` and `parquet` are new. They are the official Apache crates and the standard Rust implementation. Default features are off. `parquet` gets only `arrow` and `zstd`, and `zstd` is already in the lockfile.

## Design

- **Trajectory table, version 1.** The columns above, plus `next.terminated`, `next.truncated`, `state_digest`, `seed` and `policy_version`. Anything the recorder did not capture is null, never made up. `observation.state` and `action` are each either `Int32` (JSON Lines) or `Binary` (tapes).
- The recordings hold the observation *after* each step. The writer shifts it by one row. The last observation and digest go in `next.observation.state` and `next.state_digest`, which are null on every other row. That keeps the file lossless without storing each observation twice, and it marks where an episode ends even if neither stop flag is set.
- **Tree table, version 1.** `tree_index`, `node_index`, `parent_index`, `depth`, `state_digest`, `episode_index`, `frame_index`, `visits`, `value`. The writer assigns the node number and works out depth, so a child cannot point at a later or missing parent.
- Table name and version are in the schema metadata. The reader refuses an unknown version or different columns.
- A row group closes at a row limit or a byte limit, whichever comes first. Only one group is held in memory. The byte limit matters because 65,536 rows of large observations would not fit.
- Both formats need a footer, so a half-written file cannot be opened as a complete one.

## Blast-radius hypothesis

A new crate that nothing depends on. The only shared files touched are the workspace member list and `Cargo.lock`. No engine file changes. The risks are a wrong observation shift, silently lost rows after a failed write, and offset overflow with very large observations. Tests cover each.
