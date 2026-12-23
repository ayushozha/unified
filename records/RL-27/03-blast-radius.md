# RL-27 · Blast radius

## What changed

- New crate `wlk-observation-frames`: a 160-byte frame header, a checked borrowed view, an explicit copy and a batch copy. It forbids `unsafe` and has no engine dependency.
- `wasmer-world` gains `Pool::snapshots()`. The crate is a test dependency there.
- The Python binding gains `src/frames.rs`, `wasmer_rl/frames.py`, one dependency and three lines of registration.
- `crc32fast` is new to the WLK lockfile. It was already in the main lockfile.

## Who is affected

Only callers who ask for a frame. The step API, integer observations and the Gymnasium and OpenEnv adapters are unchanged.

## Measured cost

Times are p50 / p95 / p99 in microseconds, on a contended machine (load averages 48 to 116). "Read" adds one pass over every byte.

| Content | View | View, read | Byte copy, read | Base64 JSON, read |
| --- | --- | --- | --- | --- |
| 84x84x4 `u8` | 0.54 / 0.71 / 0.88 | 1.9 / 2.3 / 3.8 | 2.4 / 2.7 / 3.3 | 32.7 / 40.6 / 82.5 |
| 224x224x3 `u8` | 0.58 / 0.71 / 1.6 | 7.5 / 9.2 / 13.2 | 9.5 / 12.8 / 14.9 | 165 / 180 / 245 |
| 1080p RGB | 2.8 / 5.3 / 6.8 | 323 / 476 / 631 | 557 / 1066 / 2876 | 9376 / 13671 / 22266 |
| 1 s, 48 kHz stereo `i16` | 0.54 / 0.71 / 1.0 | 8.9 / 10.5 / 13.3 | 15.4 / 17.6 / 36.3 | 255 / 328 / 846 |
| 64 x 84x84x4 batch | 146 / 214 / 344 | 166 / 236 / 372 | 190 / 262 / 335 | not run |

A single view copied 0 payload bytes. The batch copied each payload once, against twice for the baseline.

## Where it loses

- At p99, a fully read 84x84x4 view was slower than a copy (3.8 against 3.3 µs), and so was a 64-frame batch.
- An eight-lane Python pool took 148 µs per vector step. Gymnasium took 29 µs in one process and 124 µs with shared-memory workers. Neither Gymnasium runner sandboxes the environment.

## Edge cases found

EC-470 to EC-476: overlapping strides, negative addresses, overflowing bounds, pinned checkpoints, deferred page faults, stale frames and PNG batches.

## Not covered

- Linux and Windows were not built or run. Off macOS the checkpoint may be copied by the engine before a frame is read; that cost was not measured.
- PNG decoding, DLPack capsules, GPU transfer and adapter support for `Box` observation spaces.
- `cargo clippy` with dependencies included stops on an existing finding in `lib/package/src/resolver/inputs.rs`, which this change does not touch. The changed crates are clean with `--no-deps`.

## Revert

`git revert -m 1 <merge_sha>`.
