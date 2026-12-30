# INT-02r · Reuse a checked table layout on matching library copies

Local comparison on macOS arm64 with a fixed jointfinal release control. Warm open and complete checkout medians decreased in all six passes. The changes cleared the comparison rule for both phases. No later-feed speedup was established. No merge approval has been given.

| Area | Change | Evidence |
| --- | --- | --- |
| Memory and lifetime | Each charged template can hold one cell and two immutable maps. Admission reserves allocation headers, map storage and a conservative node per possible entry. Without capacity for the layout the ordinary library may still fit. Live graphs can hold references after eviction. | Median footprint after 16 sessions moved from 479.16 to 473.84 MiB and RSS from 690.71 to 678.66 MiB. These are process observations. An isolated diagnostic produced four cold layouts. On the next four checkouts all 16 layout assignments and 24 library or forwarder lookups hit. The six resident entries charged 64,055,110 bytes of 67,108,864. There were no evictions. |
| State isolation | Retain one complete, successfully checked pair of maps only for the original immutable metadata allocation and an exact match of base, table and incoming cursor. Recompute any mismatch with the original checks. | Tests changed library order, both bases and the cursor. Four competing first callers kept their own cursor results. Dropping a changed graph preserved the original layout. |
| Sandbox checks | The retained result contains integer indices only. The weak metadata owner prevents address reuse, including when the library copy replaces its metadata. There are no live host functions, guest files or instance handles in the cell. | Replacements before and after first use followed their own assignments. Overflow and a segment outside the table reservation both failed without replacing the validated layout. |
| Platforms | Only native sys configurations can charge a cell. Both native and browser library representations now use immutable map handles. | Release timings cover macOS arm64. The Linux dylink suites passed 85 tests with 1 ignored on each architecture, arm64 under HVF and x86_64 under TCG. Browser behavior and Linux checkout timings remain unverified. |
| Compilers | The cell belongs to an already prepared library and cannot widen the compiler, module or visibility key of its parent. | Cranelift ran the release and loader tests. SDK parity on LLVM and Singlepass remains unverified. |
| Public interfaces | The Rust cache statistics can now report a larger byte charge. Public methods, C and guest ABI, wire format and Python SDK are unchanged. | The tight-budget and replacement test retained a plain template and verified that map references were released after the final user dropped its graph. |
| Latency | A hit reuses the ordered maps by reference. New cells cost more memory. A changed key pays the ordinary checked assignment cost and may increase evictions. | Warm open p50, p95 and p99 moved from 40.92, 43.60, 45.16 ms to 37.93, 41.31, 42.01 ms. Full checkout moved from 47.81, 51.30, 52.65 ms to 44.35, 48.76, 50.55 ms. The median later feed moved from 207.9 to 212.3 µs. |
| Rollback | The independent production and test diff is 04a38913..c6d3424b. No persistent state or migration is introduced. | A temporary copy of the jointfinal control accepted and reversed the exact patch byte for byte. The measurement source manifest also records the combined patch digest. |

The earlier six-entry diagnostic charged 52,806,710 bytes. This run charged an additional 11,248,400 bytes and left 3,053,754 bytes of headroom. The loader charge measures admission cost, separate from process footprint. See the [diagnostic patch](slot-layout-trace.patch).

## Follow-up with ten paired passes

Q stages the table index and its write together. R reuses an immutable layout after validating its inputs. The control is jointfinal.

The original six-pass verdict above stands for that series. This independent ten-pass comparison uses the same binaries and keeps both sample sets separate. Ten paired passes ran in alternating order across five builds. Each new process used one pool and 16 fresh interpreters. The first checkout was cold. Full time includes open, a checked state change, five feeds and close. Timings omit pool creation and destruction. The experiment does not measure first-time package download.

R alone lowered warm open from 42.20 to 39.07 ms, a 7.41% reduction. The open result repeated. Full checkout moved from 49.26 to 46.07 ms. Its earlier clear win did not repeat. In each standalone comparison, all ten opening medians and nine full medians improved. The scoring rule requires consistent direction across all paired processes.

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

The four macOS package checks ran on the release overlay. The runtime test was filtered to the existing machine and engine isolation case. The existing unused CompilerConfig import in kill.rs:331 remains in the test build. It also appears on the control. A shell error occurred after the original four checks finished. A separate clean rerun confirmed all four results.

With INT-02q and INT-02r together, warm open and complete checkout medians were 36.79 and 43.31 ms. Both improved over the control in six of six passes, and over layout reuse alone in four of six. The joint profile had zero assignment and 189 binding samples among 5,447 launch samples. The control had 637 and 387 among 5,746. These combined observations do not isolate staging.

- `cargo +nightly test --locked --release -p wasix-exec --lib` returned 118 passed, 0 failed, 2 ignored, 0 measured, 0 filtered out.
- `cargo +nightly test --locked --release -p wasmer-sdk --lib` returned 189 passed, 0 failed, 0 ignored, 0 measured, 0 filtered out.
- `cargo +nightly test --locked --release -p wasix-dylink --features engine-tests --lib` returned 85 passed, 0 failed, 1 ignored, 0 measured, 0 filtered out.
- `cargo +nightly test --locked --release -p wasix-runtime --lib -- dylink_cache_reuses_preparation_across_machines_and_isolates_engines --include-ignored` returned 1 passed, 0 failed, 0 ignored, 0 measured, 33 filtered out.

Pairs are Darwin ri_phys_footprint and RSS in bytes after garbage collection. System compression counts changed by 0 across the sampled intervals. These observations do not measure peak allocation or attribute background activity to one sandbox.

All timings were collected serially on one Mac. The four other builds in the alternating series can affect system conditions. The reproduction wrapper runs one pair of opposite orders at a time. Repeat three times for the same per-build sample count. The timing comparison covers fresh interpreter checkout and short checked feeds. The release runs did not measure the full application workload, other operating systems or browser behavior. The six cold openings per build remain near 1.2 seconds. Close p99 rose from 6.40 to 7.77 ms and later-feed p99 from 305 to 403 µs. The overall comparisons for those two phases were inconclusive. Additional libraries can exceed the remaining cache budget.

After a non-fast-forward merge run `git revert -m 1 <merge_sha>`.
