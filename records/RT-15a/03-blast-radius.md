# RT-15a · Shared HDR latency reporting

The WLK runners now record sample counts and rare latency estimates from a common Rust histogram while keeping the three existing exact percentiles.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | The bounded histogram is allocated after sampling. The Python process includes the working array. The short-lived helper's memory is excluded. Final physical footprint and RSS were 18,006,640 and 40,599,552 bytes, then 18,973,296 and 41,566,208 bytes. |
| Determinism and branch isolation | Determinism | The same 20,000 values were replayed eleven times per path. Hashes of all original summary fields matched. |
| Security and escape surface | Input handling | Only unsigned samples are accepted. Invalid JSON, zero-length lists, booleans and overflows are rejected. |
| Cross platform parity | Platforms | macOS arm64 with system Python and SDK Python. Linux x86_64 and arm64 remain unmeasured. |
| Compiler tier compatibility | Compiler | The shared helper is built with locked nightly Cargo dependencies. No engine compiler changed. |
| Api and abi stability | API | The two new keys carry a number or null for insufficient observations. Existing exact columns are unchanged. |
| Hot path latency impact | Postprocessing time | Summarizing the 20,000 samples cost 12.882 ms at the median versus 3.635 ms before. This cost is outside the guest timing. The following timings refer to complete reports. Warm p50 / p95 / p99 were 3,634,667 / 3,911,917 / 3,911,917 ns, then 12,881,958 / 33,903,541 / 33,903,541 ns. Throughput was 270.16 and 59.86 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Three Rust tests passed.
- Five system Python tests passed.
- The same five tests passed on Python 3.12.
- Clippy passed with warnings denied.
- The existing runner passed Ruff.
- Ruff passed on the changed Python files.
- Formatting passed on the changed Python files.
- 20,000 live steps were measured and verified. Both tail estimates met the precision check.

This covers WLK's shared collector. Standalone Rust, RL and Forge reports still need integration. The parent memory counters exclude the reporting subprocess.
