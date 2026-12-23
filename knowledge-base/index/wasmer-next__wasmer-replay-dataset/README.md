# Crate Index: `wasmer-replay-dataset` (`vendor/wasmer-next/lib/sdk/replay-dataset`)

- **Source tree:** `wasmer-next` · **Files:** `7` · **Lines:** `1128` · **Functions:** `52` (`22` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/import.rs` | 111 | 3 (2) | — | Convert recordings made by the existing recorders. |
| `src/lib.rs` | 38 | 0 (0) | — | SHA-256 of a world or snapshot, as the recorder computed it. |
| `src/main.rs` | 57 | 2 (0) | — | `wasmer-replay-dataset <episodes.jsonl> <output.parquet\|output.arrow> [policy version]` |
| `src/read.rs` | 216 | 16 (4) | — | Load the files back, one batch at a time. |
| `src/table.rs` | 242 | 12 (9) | — | Versioned schemas and the row-group sink shared by both tables. |
| `src/trajectory.rs` | 342 | 15 (4) | — | One row per step, with the observation that the action was chosen from. |
| `src/tree.rs` | 122 | 4 (3) | — | One row per branch point, linked to its parent and to the step that led to it. |
