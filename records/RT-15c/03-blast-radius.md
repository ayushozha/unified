# RT-15c · Native OmniWorld tail latency

OmniWorld now includes HDR latency measurements in the first stage and ten checkpoint and engine reports. Each distribution keeps its own observed count.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | The histogram and unit conversion use temporary host memory after samples are captured. Two cross-store vectors stay live until reporting. Final physical footprint and RSS were 115,311,216 and 121,634,816 bytes, then 111,919,680 and 127,467,520 bytes. |
| Determinism and branch isolation | Determinism | Both paths hashed the same raw trace and 51 sets of original percentiles. Their digests matched. |
| Security and escape surface | Input validation | The source is an elapsed host time. Reject negative, nonfinite or overflowing values before casting. Exclude byte counts and learning data. |
| Cross platform parity | Platforms | The installed ARM Mac ran the native fixtures. The Linux paths remain unmeasured. |
| Compiler tier compatibility | Compiler | The locked native build and library tests passed. Compiler backends and generated guest code are unchanged. |
| Api and abi stability | API | The reports retain historical fields. Each new histogram declares units in nanoseconds. A source key can retain its original suffix. |
| Hot path latency impact | Time | Postprocessing 10,000 samples cost 79.334 more microseconds at the median. This operation follows collection of guest times. Totals surrounding the report can include that work. Warm p50 / p95 / p99 were 25,166 / 25,583 / 26,333 ns, then 104,500 / 173,792 / 261,500 ns. Throughput was 39756.28 and 9582.14 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- All OmniWorld targets compiled.
- Three original tests and two conversion tests passed.
- The shared library passed strict Clippy.
- Five unit tests and one fleet integration test passed. Nine opt-in cases were excluded here.
- Five additional CPython, HTTP, memory and checkpoint tests passed.
- No Clippy warning on an added line. There were 28 other warning locations.
- 10,000 snapshots, 10,000 restores, 1,000 rewinds and the 4,096-world check passed.
- Ruff passed.
- Formatting passed.
- All 51 pairs preserved existing summaries and passed both rank checks.

Every native target compiled. The full CHK-02 scenario and bridge tests were exercised. Other large benchmark scenarios were not replayed. Clippy reported 28 warnings outside the new lines and Cargo warned about proc-macro-error2.
