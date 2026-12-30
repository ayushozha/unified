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
