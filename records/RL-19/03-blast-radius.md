# RL-19 · Blast radius

## What changed

- New crate `wasmer-replay-dataset` in `vendor/wasmer-next/lib/sdk/replay-dataset`, with a small command and a reader.
- One line in the `vendor/wasmer-next/Cargo.toml` member list. `Cargo.lock` gains the Apache `arrow-*` and `parquet` crates and what they need. No existing package changes version. In the lockfile, `ahash` now lists `const-random`, because of a feature that Arrow and Parquet turn on, and no longer lists `getrandom` 0.3.
- No existing source file changed.

## Who is affected

Nobody until they use the crate. Nothing depends on it.

## Measured cost

Apple M3 Max, 20 rounds per case, 1-minute load 31 to 40 from other builds. Speeds are the median round. Full percentiles are in `02-experiment-and-benchmark.json`.

| 200,000 scalar steps | Bytes per step | Write, million rows/s | Read, million rows/s |
| --- | ---: | ---: | ---: |
| JSON Lines (existing) | 83.1 | 4.7 | 5.3 |
| WLKR tape (existing) | 23.0 | 18.8 | 21.0 |
| Arrow | 73.0 | 11.7 | 3.0 |
| Parquet | 5.4 | 5.5 | 2.8 |

| 20,000 steps with 1 KiB of noise | Bytes per step | Write, million rows/s | Read, million rows/s |
| --- | ---: | ---: | ---: |
| JSON Lines with base64 | 1,489.6 | 0.38 | 0.62 |
| WLKR tape (existing) | 1,049.0 | 1.10 | 1.24 |
| Arrow | 1,097.2 | 2.69 | 1.34 |
| Parquet | 1,031.6 | 1.25 | 1.36 |

- Turning the same JSON Lines file into Parquet took 55.5 ms here and 295.9 ms with Python and PyArrow 26.0.1 (medians), for files of the same size.
- Peak physical footprint was 295 MB for 400,000 rows of 1 KiB and 308 MB for 1.6 million.

## Where it is worse

- **Row-by-row reading of small steps is slower than JSON Lines**: about 3 million rows a second against 5.3 million. `rows()` finds every column by name for each row. It is meant for checking files. Trainers should read whole batches.
- **The tape is still the fastest way to write small steps**, at more than three times Parquet's speed. Record to a tape and export afterwards. The tape has no episode, seed or time columns, so it is not a like-for-like comparison.
- The scalar run is regular and compresses very well. Do not expect 5.4 bytes per step from noisy data. The noise table is the worst case.

## Edge cases found

EC-440 to EC-444. Two were bugs caught here before merge: Parquet files read back without their version (EC-442), and macOS footprint growing with the length of the run (EC-444).

## Not covered

- Homebrew `python3.14` has no `pyarrow`, so that check was NOT RUN there. PyArrow 26.0.1 and `datasets` 5.2.0 opened the files from an existing local Python 3.12 environment. Nothing was installed.
- LeRobot and Minari loaders: NOT RUN, not installed. A LeRobot dataset also needs its own `meta/` files, which this does not write.
- Linux and Windows builds, `cargo deny`: NOT RUN.
- Tree table speed: NOT MEASURED.
- Branch trees are exported only when the caller adds the nodes. The Qwen tree trainer is not connected.

## Revert

`git revert -m 1 <merge_sha>`.
