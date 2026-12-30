# INT-02k · Sharing library preparation within a client

Local evidence for INT-02k on macOS arm64. The warm checkout experiment passed. The optional native engine fixture still fails to compile on untouched main. Merge approval remains unset.

| Area | Exposure | Evidence |
| --- | --- | --- |
| Memory and lifetime | Each client can retain up to 64 MiB of charged entries. Shared sources use weak owners. Copied inputs and parsed metadata are charged under the existing policy. Concurrent users can keep a value alive after eviction. Multiple clients each have their own budget. | Physical footprint after 16 sessions changed from 485.90 to 473.85 MiB and RSS from 688.78 to 679.45 MiB across the two-process medians. The candidate observations are inside the baseline ranges. All processes ended with one Python thread and four descriptors. Long-running memory behavior remains unverified. |
| State isolation | Only immutable preparation crosses machines. Fresh stores, memory, globals, function tables, imports, thread-local data and private files stay with each command. | The new SDK test ran the same library twice and returned 17 both times. A second client held no entries. Across 64 timed sessions neither the prior global nor the prior file survived a fresh checkout. |
| Sandbox and validation | Use the existing cache identities for the executable, library bytes, visibility and engine. Command-specific engine overrides bypass sharing. Module validation and dynamic linking still run at their existing sites. This feature adds no external artifact path. | A changed side library missed and returned 31. A custom engine command returned 17 without changing cache statistics. The runtime test confirmed engine isolation. |
| Platforms | Only native sys builds outside wasm32 enable this SDK path. The browser path keeps its prior behavior. | The release and regression evidence covers macOS arm64. Linux arm64, Linux x86_64, Windows and browser parity remain unverified. |
| Compilers | The supplied SDK engines share only their client cache. An extension that changes the command engine stays outside this cache. | Cranelift ran the release trials. LLVM and Singlepass were outside this SDK comparison. |
| API and ABI | ClientState is internal. The existing public SDK configuration and MachineBuilder API are unchanged. | No Python method, WASIX guest ABI, C symbol or serialized format changed. The existing runtime cache test passed. Downstream Rust clients were not exhaustively rebuilt. |
| Latency and overhead | Miss-heavy workloads may pay for metadata or frequent eviction. An instrumented 32 MiB variant evicted 17 entries in five sessions. The 64 MiB diagnostic kept the full set. | Warm open p50, p95 and p99 fell from 146.03, 148.20 and 149.82 ms to 71.86, 74.20 and 75.61 ms. Complete p50 fell from 155.46 to 79.18 ms. Later feeds had no clear improvement. Cold opens remained near 1.2 seconds. |
| Rollback | The cache is process-local. Removing the wiring restores machine-local preparation. A dependent forwarder change must first be removed if both are present. | The source delta passed a reverse patch check against 2cff8de2. No persistent migration or deployment is needed. |

## Checks

- Both compared wheels built from the same shared pool and main analysis. Only the stated implementation changed in the candidate release.
- Verified 64 private checkouts and 384 live results across four processes. Raw data reproduced the p50, p95 and p99 results and all after-session-16 memory observations.
- The both64 overlay passed 118 wasix-exec, 189 SDK and 56 default wasix-dylink tests in separate package runs, with three ignored.
- One targeted runtime isolation test passed. The other 33 runtime tests were filtered.
- The combined final64 wheel passed 131 core and 9 adapter tests. This includes INT-02l. No separate full Python test result is claimed for both64.
- Clippy completed with warnings on main and final64. The SDK reported 112 and 114 warnings respectively. Two additional style warnings in the shared INT-02j code suggest TableAnalysisCache::default() in place of Default::default().
- Unmodified main cannot compile the optional engine tests. All 21 errors concern the missing Store import and Root::prepare_test_code fixture. This remains unresolved on these branches.
- Restoring only the missing test fixtures yielded 78 passes on main and 79 on final64, one ignored on each. All original assertions ran unchanged. The added forwarding test passed. The helper patch was excluded from release builds.

The external test-only patch imports wasmer::Store and calls Root::prepare_code through wlk_host::block_on with the existing QueueHost, wasix_exec::Compile and the test store engine. Its SHA-256 is 693faf17b13dcd5b3f9584443e8ceba22ebc0d9fe9360a6ea23a75274c51780d. Original tests, production behavior and all measured sources are unchanged by that diagnostic. The two poolproof runs at 01:03 and 01:04 UTC preceded the both64 runs at 02:29 UTC by approximately 85 minutes. Both releases ran twice, across separate measurement windows. The reproduction wrapper interleaves them in opposite orders.

After a non-fast-forward merge use `git revert -m 1 <merge_sha>`.
