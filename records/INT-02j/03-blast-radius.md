# INT-02j · Reusing one immutable image scan

Local experiment. The analysis unit tests passed on later combined builds. Independent platform checks remain pending. No publication or merge approval.

| Area | Exposure | Evidence |
| --- | --- | --- |
| Memory and lifetime | Each compilation owner holds at most one cached result, its key and a weak byte owner. A different key replaces the entry. In-flight callers finish on their own references. The weak reference may retain the owner allocation until replacement. It takes no strong reference to the image, memory or instance. | After 16 sessions, the median Darwin footprint across the two processes rose from 474.44 to 485.90 MiB and RSS from 686.88 to 688.78 MiB. Both candidate ranges bracketed the baseline. The four processes returned to four descriptors and one Python thread. This short observation cannot establish long-run memory behavior. |
| State isolation | The loader shares only two booleans about the source. Each invocation applies its own hooks before using the result. Reusing a table, linked process or any guest state here would couple otherwise independent sessions. | All 64 primary checkouts began with an empty workspace path and no prior global. Every session retained its own values on five subsequent calls. |
| Sandbox and validation | Reuse requires a shared immutable image, matching live owner, byte range, engine and module. The cache never uses a path or a recorded digest as a substitute. Copied bytes and unavailable locks trigger a new scan. | The only new lookup in run_next follows the successful loader result. Every launch still passes through NativeLoader validation and with_image_analysis. Host filesystems must honor the existing Image::shared immutability contract. |
| Platforms | Only the native SDK with the sys feature enables the cache. Other Loader implementations default to no cache. | The measured build ran on macOS arm64. Linux arm64, Linux x86_64 and browser targets remain unverified. |
| Compilers | The comparison uses process-local module and engine identifiers. A command with custom engine settings uses its own compilation owner. | The measured release wheels used Cranelift. LLVM and Singlepass were outside this comparison. |
| API and ABI | A new default method on the Rust Loader trait exposes optional host-owned storage. The runtime re-exports its opaque type. | No Python entry point, WASIX guest ABI, C symbol or serialized format changed. Existing loader implementations can use the provided default. Downstream Rust consumers were not exhaustively rebuilt. |
| Latency and overhead | A cache hit still checks the exact identity and locks one slot. A miss scans outside the lock. A workload rotating through different images can miss on every call. | In 30 warm launches per build, open p50, p95 and p99 fell from 172.57, 175.65 and 177.55 ms to 146.03, 148.20 and 149.82 ms. Complete checkout p50 fell from 181.92 to 155.46 ms. The 150 later feeds per wheel had medians of 237.71 and 234.04 µs with no clear change. First launches remained around 1.2 s. |
| Rollback | The new slot is process-local. The SDK reads no persistent cache or migration from this change. | A complete reverse patch check against 2cff8de2 passed locally. No remote or production deployment changed. |

## Checks

- Both measured wheels built on the same pool source 4a53cb9b. The candidate applied only the vendor diff from main 2cff8de2 through 127a5eb5.
- The driver checked 64 private sessions and 384 outputs for the primary comparison. Both pairs of raw runs match the reported percentiles, native binary hashes and Python source hashes.
- Five fresh sessions on a separate 32 MiB library cache diagnostic passed the output and clean-global checks. The cache logged 0 hits, 20 misses and 17 evictions.
- Both later combined releases at both64 and final64 included this exact source delta. Each passed 118 exec tests with two ignored, including hook changes, concurrent admissions, different bytes under an equal recorded hash, and changes to owner, engine and module.
- Both combined releases passed all 189 SDK tests, including owner separation and validation on a cached module. The original poolproof wheel was timed separately.
- Clippy completed with warnings on main and final64. The SDK emitted 112 and 114 warnings respectively. Two new style warnings refer to Default::default() in the analysis cache constructors.

The pool baseline ran about 32 minutes before the candidate. A second comparison in the same measurement window held a 32 MiB library cache constant. Adding only the main analysis cache reduced open p50 from 172.66 to 145.56 ms. The library cache and generated forwarder experiments are separate local overlays. A separate untimed trace found that main, SQLite, SSL and crypto together cost 50.09 MiB under the conservative cache accounting rules. Each new main admission displaced all three side libraries. None of those diagnostic overlays ships in INT-02j.

After a non-fast-forward merge use `git revert -m 1 <merge_sha>`.
