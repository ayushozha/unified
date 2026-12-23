# Replay datasets

Turn recorded runs into Arrow or Parquet tables that data tools can open.

```sh
cargo run --release -p wasmer-replay-dataset -- episodes.jsonl episodes.parquet policy-7
```

The input is the episode JSON Lines format that `wasmer-rl verify-parity` reads. The command writes a temporary file first and refuses to replace an existing output.

From Rust, use `import_episodes` for JSON Lines, `import_tape` for a WLKR tape made by `wlk_record::Recorder`, or `TrajectoryWriter` directly. `TreeWriter` stores the branches of a search. `Reader` loads both tables from either format.

## Trajectory table, version 1

One row per step. Names follow the LeRobot frame table.

| Column | Type | Meaning |
| --- | --- | --- |
| `index` | int64 | Row number in the file |
| `episode_index` | int64 | Episode number in the file |
| `frame_index` | int64 | Step number in the episode, from zero |
| `timestamp` | float64, nullable | Seconds since the episode began |
| `observation.state` | int32 or binary | What the policy saw **before** the action |
| `state_digest` | binary, nullable | SHA-256 of the world before the action |
| `action` | int32 or binary | The action taken |
| `next.reward` | float64 | Reward for the action |
| `next.done` | bool | `next.terminated` or `next.truncated` |
| `next.terminated`, `next.truncated` | bool | Gymnasium stop flags |
| `next.observation.state` | as `observation.state`, nullable | Final observation. Set only on an episode's last row |
| `next.state_digest` | binary, nullable | Final digest. Set only on an episode's last row |
| `seed` | uint64, nullable | Reset seed |
| `policy_version` | string, nullable | Policy or model that chose the actions |

For any other row, the next observation is on the following row. A last row with neither stop flag means that recording stopped early.

## Tree table, version 1

One row per branch point: `tree_index`, `node_index`, `parent_index` (null for a root), `depth`, `state_digest`, `episode_index` and `frame_index` of the step that led there, `visits` and `value`. Parents always come before children. Nothing in the SDK records a tree on its own, so the code that calls `World::fork` adds the nodes.

A null means that the recorder did not capture the value. The table name and version are in the file's schema metadata under `wasmer.replay.table` and `wasmer.replay.version`. `Reader` refuses any other version.

## Limits

- Rows are written in groups of 65,536 rows or 64 MiB of observations and actions, whichever comes first. Change this with `GroupLimits`. The writer holds one group in memory. With the defaults, a long run of 1 KiB observations peaked near 0.3 GiB on macOS. Use smaller groups to lower that. `TreeWriter` also keeps 16 bytes per node.
- One observation or action can be up to 256 MiB.
- A file without its footer is refused, so an interrupted export cannot pass for a complete one. Changed bytes inside a complete file are not always detected. Hash the file if you need that.
- Files can contain private observations. Treat them like the recording they came from.
