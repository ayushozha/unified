# INT-02u · Check Asyncify export names directly on native modules

Local comparison on macOS arm64 with a fixed jointfinal release control. The standalone trial did not establish a speedup. The open median decreased in four of six passes and the complete median in three of six. All phase comparisons were inconclusive. No merge approval has been given.

| Area | Change | Evidence |
| --- | --- | --- |
| Memory and lifetime | The check borrows a read-only map for the duration of a single predicate. No descriptor, artifact reference or result is cached. | Median footprint after 16 sessions moved from 479.16 to 471.35 MiB and RSS from 690.71 to 675.42 MiB. These are process observations. |
| State isolation | Each call reads its own module in the original check order. There is no shared mutable state. | The exact-name test accepted a complete set and rejected a modified name in each of the five positions. Existing WASIX tests retained their outcomes. |
| Sandbox checks | Selecting support by type would silently change the behavior of modules with all five export names but a wrong signature. Asking a non-native backend for native metadata is also invalid. | Check all five exact names against the verified sys module index. Use the existing public iterator on any other backend. Leave type and instance checks in Asyncify::new. A wrongly typed export still reached the binding error. |
| Platforms | Only non-wasm sys builds with a sys artifact enter the native branch. Browser and other backend modules use the previous fallback. | Release timings cover macOS arm64. The Linux exec suites passed 140 tests with 2 ignored on each architecture, arm64 under HVF and x86_64 under TCG. Browser behavior and Linux checkout timings remain unverified. |
| Compilers | The native implementation of Module::exports maps each key in ModuleInfo::exports to one typed descriptor without filtering. The fast check only needs those same keys. | The release trial used Cranelift. Native runtime parity with Singlepass or LLVM remains unverified. |
| Public interfaces | The helper stays crate-private. Fork import selection and state creation retain the original criteria. | No public API, C symbol, guest ABI or serialized data changes. The native release packages compiled against the same call sites. |
| Latency | The native branch replaces up to five typed iterator walks with up to five exact membership checks. Small modules may benefit less. | Warm open p50, p95 and p99 moved from 40.92, 43.60, 45.16 ms to 40.78, 46.69, 48.03 ms. Full checkout moved from 47.81, 51.30, 52.65 ms to 47.74, 55.45, 56.69 ms. The median later feed moved from 207.9 to 219.9 µs. |
| Rollback | The independent production and test diff is 2cff8de2..007e0523. No persistent state or migration is introduced. | A temporary copy of the jointfinal control accepted and reversed the exact patch byte for byte. The measurement source manifest also records the combined patch digest. |

The standalone performance gate remains open because the comparison was inconclusive. All measured correctness checks passed.

## Validation

The optional engine tests on untouched main lack a Store import and Root::prepare_test_code. The control and candidate contain the same isolated helper repair with no change to production execution or existing assertions. SHA-256 693faf17b13dcd5b3f9584443e8ceba22ebc0d9fe9360a6ea23a75274c51780d.

The four macOS package checks ran on the release overlay. The runtime test was filtered to the existing machine and engine isolation case. The existing unused CompilerConfig import in kill.rs:331 remains in the test build. It also appears on the control.

The name check appeared in 169 of 5,746 launch samples on the control and none of 5,571 on the candidate. This is a separate profile.

- `cargo +nightly test --locked --release -p wasix-exec --lib` returned 120 passed, 0 failed, 2 ignored, 0 measured, 0 filtered out.
- `cargo +nightly test --locked --release -p wasmer-sdk --lib` returned 189 passed, 0 failed, 0 ignored, 0 measured, 0 filtered out.
- `cargo +nightly test --locked --release -p wasix-dylink --features engine-tests --lib` returned 81 passed, 0 failed, 1 ignored, 0 measured, 0 filtered out.
- `cargo +nightly test --locked --release -p wasix-runtime --lib -- dylink_cache_reuses_preparation_across_machines_and_isolates_engines --include-ignored` returned 1 passed, 0 failed, 0 ignored, 0 measured, 33 filtered out.

Pairs are Darwin ri_phys_footprint and RSS in bytes after garbage collection. System compression counts changed by 0 across the sampled intervals. These observations do not measure peak allocation or attribute background activity to one sandbox.

All timings were collected serially on one Mac. The four other builds in the alternating series can affect system conditions. The reproduction wrapper runs one pair of opposite orders at a time. Repeat three times for the same per-build sample count. The timing comparison covers fresh interpreter checkout and short checked feeds. The release runs did not measure the full application workload, other operating systems or browser behavior. The fifth process had a 46.12 ms median open. Warm open p95 rose from 43.60 to 46.69 ms, p99 from 45.16 to 48.03 ms, and later-feed p99 from 305 to 451 µs. The disappearance of a sampled function does not establish an end-to-end benefit.

After a non-fast-forward merge run `git revert -m 1 <merge_sha>`.
