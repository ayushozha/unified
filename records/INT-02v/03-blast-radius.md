# INT-02v · Look up first-export names by index in dense modules

Local comparison on macOS arm64 with a fixed jointfinal release control. The standalone trial did not establish a speedup for both warm open and complete checkout. The candidate had lower medians in 9 of 10 passes for open and 9 of 10 for complete checkout. No merge approval has been given.

| Area | Change | Evidence |
| --- | --- | --- |
| Memory and lifetime | Only immutable metadata owns the optional names. Conversion briefly retains the original map and an empty slot array. The native policy still charges the original tree allocation estimate with spare string capacity. The enclosing size calculation includes the enum. Cache limits are unchanged. | Median footprint after 16 sessions moved from 478.70 to 474.27 MiB and RSS from 683.73 to 677.00 MiB. These are process observations. The accounting test covers excess string capacity and the retained charge. |
| State isolation | Collect first aliases in declaration order. Compact only if the entire index range fits the original key and value payload. Use checked offsets, bounds checks and an explicit missing entry. Empty, sparse or unreserved ranges retain the ordered map. | The alias test exports z before a and checks the empty name, missing prefix, interior hole, end and maximum index. All runtime handles still come from the current instance. |
| Sandbox checks | Validate metadata as before. Test the range before adding one or reserving storage. A failed reservation keeps the tree. The final typed export lookup remains in the graph. | The extreme-span test uses both zero and the maximum u32 index without a dense allocation. The isolation checks cover fresh globals and files in every new session. Reservation failure was not injected. |
| Platforms | Index storage depends on the target sizes of the original map entry and optional string. Native cache accounting retains its original build guard. | Release timings cover macOS arm64. The Linux dylink suites passed 84 tests with 1 ignored on each architecture, arm64 under HVF and x86_64 under TCG. Browser behavior and Linux checkout timings remain unverified. |
| Compilers | The raw and compiled module paths share the metadata builder. This introduces no compiler flag or machine code format change. | The new raw-module tests and existing engine tests use the same builder. No separate compiler tier sweep was run. |
| Public interfaces | The enum and metadata field are private. The internal function still takes a u32 index and returns an optional borrowed string. | The release overlays have identical guest files and no SDK source change. |
| Latency | Dense name lookups use a checked array access after the first conversion. Sparse modules still search the tree. The second lookup in the live instance remains. | Warm open p50, p95 and p99 moved from 42.20, 43.45, 44.94 ms to 41.51, 43.06, 44.53 ms. Full checkout moved from 49.26, 51.12, 52.55 ms to 48.59, 50.18, 52.22 ms. The median later feed moved from 224.5 to 226.5 µs. |
| Rollback | The independent production and test diff is 2cff8de2..5278094f. No persistent state or migration is introduced. | A temporary copy of the jointfinal control accepted and reversed the exact patch byte for byte. The measurement source manifest also records the combined patch digest. |

## Checkout results

Ten paired passes ran in alternating order across five builds. Each new process used one pool and 16 fresh interpreters. The first checkout was cold. Full time includes open, a checked state change, five feeds and close. Timings omit pool creation and destruction. The experiment does not measure first-time package download. The first pass ran jointfinal, layout, staged, shared and names in that order. Even passes reversed it. The two-build wrapper reproduces a pair of opposite orders. The full local series used tools/phase-series.py checklink 10 jointfinal layout staged shared names.

Times are p50 / p95 / p99. Cold tails both equal the maximum of ten first checkouts. Warm counts are 150 checkouts and 750 later feeds per build. The last column gives median process footprint and resident memory after 16 sessions.

| Build | Cold open (ms) | Cold full (ms) | Warm open (ms) | Warm full (ms) |
| --- | --- | --- | --- | --- |
| Control | 1244.17 / 1310.88 / 1310.88 | 1251.87 / 1318.45 / 1318.45 | 42.20 / 43.45 / 44.94 | 49.26 / 51.12 / 52.55 |
| V only | 1245.71 / 1273.33 / 1273.33 | 1253.90 / 1280.70 / 1280.70 | 41.51 / 43.06 / 44.53 | 48.59 / 50.18 / 52.22 |

| Build | Seed (µs) | Later feed (µs) | Close (ms) | Footprint / RSS (MiB) |
| --- | --- | --- | --- | --- |
| Control | 488.00 / 582.71 / 663.71 | 224.48 / 299.67 / 320.67 | 5.43 / 5.80 / 6.25 | 478.70 / 683.73 |
| V only | 483.10 / 577.50 / 781.38 | 226.46 / 306.00 / 331.58 | 5.44 / 5.71 / 6.33 | 474.27 / 677.00 |

The standalone performance gate remains open because the comparison was inconclusive. All measured correctness checks passed.

## Validation

The optional engine tests on untouched main lack a Store import and Root::prepare_test_code. The control and candidate contain the same isolated helper repair with no change to production execution or existing assertions. SHA-256 693faf17b13dcd5b3f9584443e8ceba22ebc0d9fe9360a6ea23a75274c51780d.

The four macOS package checks ran on the release overlay. The runtime test was filtered to the existing machine and engine isolation case.

- `cargo +nightly test --locked --release -p wasix-exec --lib` returned 118 passed, 0 failed, 2 ignored, 0 measured, 0 filtered out.
- `cargo +nightly test --locked --release -p wasmer-sdk --lib` returned 189 passed, 0 failed, 0 ignored, 0 measured, 0 filtered out.
- `cargo +nightly test --locked --release -p wasix-dylink --features engine-tests --lib` returned 84 passed, 0 failed, 1 ignored, 0 measured, 0 filtered out.
- `cargo +nightly test --locked --release -p wasix-runtime --lib -- dylink_cache_reuses_preparation_across_machines_and_isolates_engines --include-ignored` returned 1 passed, 0 failed, 0 ignored, 0 measured, 33 filtered out.

Pairs are Darwin ri_phys_footprint and RSS in bytes after garbage collection. System compression counts changed by 0 across the sampled intervals. These observations do not measure peak allocation or attribute background activity to one sandbox.

The serial comparison covers fresh interpreter checkout and short checked feeds on one Mac. It does not measure an application workload or Linux or browser latency. The reproduction wrapper runs one pair of opposite orders at a time. First open p50 moved from 1,244.17 to 1,245.71 ms and p99 from 1,310.88 to 1,273.33 ms. Only five of ten first opens improved. The higher seed p99 of 781.38 µs versus 663.71 µs and the small warm differences are descriptive. No phase cleared the comparison rule.

After a non-fast-forward merge run `git revert -m 1 <merge_sha>`.
