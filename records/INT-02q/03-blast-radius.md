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
