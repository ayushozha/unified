# INT-02q · Stage each slot and its optional table write together

Local comparison on macOS arm64 with a fixed jointfinal release control. The standalone trial did not establish a speedup. Open and complete checkout medians improved in five of six passes but the paired comparison was inconclusive. No merge approval has been given.

| Area | Change | Evidence |
| --- | --- | --- |
| Memory and lifetime | One larger entry replaces a pair of ordered maps. Modules with mostly prefilled table slots can now pay more per element. The staged map is released with its store transaction. | Median footprint after 16 sessions moved from 479.16 to 478.10 MiB and RSS from 690.71 to 682.37 MiB. These are process observations. |
| State isolation | Keep the index and optional write in one store-local ordered map. A matching claim succeeds unchanged, a different index fails, and only explicit alias resolution replaces a pending write. | The duplicate test called the original and rewritten functions and observed 42 and 77 in both the prefilled and new slots. Rollback cleared both. |
| Sandbox checks | Slot reservation, null checks, conflicting indices and write errors still go through the existing table API. Live functions remain private to one store. | The mixed-alias test forced a late write failure. Rollback included the initial segment and only successful writes. The duplicate test rejected both conflicting claims. |
| Platforms | The internal map also changes for the JavaScript target. | Release timings cover macOS arm64. The Linux dylink suites passed 82 tests with 1 ignored on each architecture, arm64 under HVF and x86_64 under TCG. Browser behavior and Linux checkout timings remain unverified. |
| Compilers | The change is downstream of compilation and relies on the engine table and function APIs. | Cranelift ran the release and optional loader tests. SDK parity on LLVM and Singlepass remains unverified. |
| Public interfaces | Only private StagedExports state and operations change. | No guest ABI, public Rust or Python interface, C symbol or serialization format changed. The release packages compiled against this delta. |
| Latency | Each new function now claims one key. Applying the resulting map also visits prior element placements. | Warm open p50, p95 and p99 moved from 40.92, 43.60, 45.16 ms to 39.96, 42.53, 44.35 ms. Full checkout moved from 47.81, 51.30, 52.65 ms to 46.64, 50.37, 52.55 ms. The median later feed moved from 207.9 to 205.0 µs. |
| Rollback | The independent production and test diff is 8d79854b..cd0df04e. No persistent state or migration is introduced. | A temporary copy of the jointfinal control accepted and reversed the exact patch byte for byte. The measurement source manifest also records the combined patch digest. |

The standalone performance gate remains open because the comparison was inconclusive. All measured correctness checks passed.

## Follow-up with ten paired passes

Q stages the table index and its write together. R reuses an immutable layout after validating its inputs. The control is jointfinal.

The original six-pass verdict above stands for that series. This independent ten-pass comparison uses the same binaries and keeps both sample sets separate. Ten paired passes ran in alternating order across five builds. Each new process used one pool and 16 fresh interpreters. The first checkout was cold. Full time includes open, a checked state change, five feeds and close. Timings omit pool creation and destruction. The experiment does not measure first-time package download.

Q alone lowered warm open from 42.20 to 41.22 ms, a 2.32% reduction. Open now passed the comparison rule. Full checkout moved from 49.26 to 48.28 ms and remained inconclusive. In each standalone comparison, all ten opening medians and nine full medians improved. The scoring rule requires consistent direction across all paired processes.

Q and R together lowered warm open from 42.20 to 37.87 ms and full checkout from 49.26 to 44.86 ms. Against R alone, adding Q reduced open by 3.07% and full time by 2.64%. All ten medians improved for both phases against either control. Cold open for Q and R together beat each control in only five of ten processes. The combined warm close improved against jointfinal. Its seed and later feed results were inconclusive. These runs do not establish a cold-start improvement.

Times are p50 / p95 / p99. Cold tails both equal the maximum of ten first checkouts. Warm counts are 150 checkouts and 750 later feeds per build. The last column gives median process footprint and resident memory after 16 sessions.

| Build | Cold open (ms) | Cold full (ms) | Warm open (ms) | Warm full (ms) |
| --- | --- | --- | --- | --- |
| Control | 1244.17 / 1310.88 / 1310.88 | 1251.87 / 1318.45 / 1318.45 | 42.20 / 43.45 / 44.94 | 49.26 / 51.12 / 52.55 |
| Q only | 1244.05 / 1273.96 / 1273.96 | 1251.93 / 1282.02 / 1282.02 | 41.22 / 42.69 / 43.13 | 48.28 / 49.90 / 50.45 |
| R only | 1248.54 / 1268.66 / 1268.66 | 1256.32 / 1276.27 / 1276.27 | 39.07 / 41.55 / 43.08 | 46.07 / 49.72 / 51.58 |
| Q + R | 1239.81 / 1282.49 / 1282.49 | 1247.54 / 1290.45 / 1290.45 | 37.87 / 39.18 / 40.41 | 44.86 / 46.13 / 47.70 |

| Build | Seed (µs) | Later feed (µs) | Close (ms) | Footprint / RSS (MiB) |
| --- | --- | --- | --- | --- |
| Control | 488.00 / 582.71 / 663.71 | 224.48 / 299.67 / 320.67 | 5.43 / 5.80 / 6.25 | 478.70 / 683.73 |
| Q only | 489.54 / 582.50 / 620.38 | 224.79 / 297.58 / 323.75 | 5.43 / 5.60 / 5.82 | 472.13 / 677.06 |
| R only | 487.23 / 598.71 / 944.29 | 227.92 / 308.17 / 341.46 | 5.36 / 5.86 / 6.57 | 472.91 / 679.57 |
| Q + R | 477.40 / 549.96 / 645.75 | 224.31 / 297.12 / 328.67 | 5.35 / 5.49 / 5.75 | 471.41 / 679.29 |

Relative to R alone, Q and R together moved warm open p99 from 43.08 to 40.41 ms and full p99 from 51.58 to 47.70 ms. Relative to jointfinal, later feed p99 rose from 320.67 to 328.67 µs. These tails are descriptive.

Recomputed all five phase scores per comparison from the raw driver files. Verified source and wheel hashes, first checkouts, footprint and RSS. All sessions completed with checked results, stable thread counts and restored descriptor counts. No system compressions were recorded in the process windows. The shared versus layout report was generated separately from the same runs with PYTHONPATH=tools. That comparison adds no samples.

## Validation

The optional engine tests on untouched main lack a Store import and Root::prepare_test_code. The control and candidate contain the same isolated helper repair with no change to production execution or existing assertions. SHA-256 693faf17b13dcd5b3f9584443e8ceba22ebc0d9fe9360a6ea23a75274c51780d.

The four macOS package checks ran on the release overlay. The runtime test was filtered to the existing machine and engine isolation case. The existing unused CompilerConfig import in kill.rs:331 remains in the test build. It also appears on the control.

With INT-02q and INT-02r together, warm open and complete checkout medians were 36.79 and 43.31 ms. Both improved over the control in six of six passes, and over layout reuse alone in four of six. The joint profile had zero assignment and 189 binding samples among 5,447 launch samples. The control had 637 and 387 among 5,746. These combined observations do not isolate staging.

- `cargo +nightly test --locked --release -p wasix-exec --lib` returned 118 passed, 0 failed, 2 ignored, 0 measured, 0 filtered out.
- `cargo +nightly test --locked --release -p wasmer-sdk --lib` returned 189 passed, 0 failed, 0 ignored, 0 measured, 0 filtered out.
- `cargo +nightly test --locked --release -p wasix-dylink --features engine-tests --lib` returned 82 passed, 0 failed, 1 ignored, 0 measured, 0 filtered out.
- `cargo +nightly test --locked --release -p wasix-runtime --lib -- dylink_cache_reuses_preparation_across_machines_and_isolates_engines --include-ignored` returned 1 passed, 0 failed, 0 ignored, 0 measured, 33 filtered out.

Pairs are Darwin ri_phys_footprint and RSS in bytes after garbage collection. System compression counts changed by 0 across the sampled intervals. These observations do not measure peak allocation or attribute background activity to one sandbox.

All timings were collected serially on one Mac. The four other builds in the alternating series can affect system conditions. The reproduction wrapper runs one pair of opposite orders at a time. Repeat three times for the same per-build sample count. The timing comparison covers fresh interpreter checkout and short checked feeds. The release runs did not measure the full application workload, other operating systems or browser behavior. A larger slot entry can add overhead when most entries are already placed. The standalone close p99 rose from 6.40 to 6.56 ms. Neither this change nor a later-feed speedup was established.

After a non-fast-forward merge run `git revert -m 1 <merge_sha>`.
