# RT-15b · Pool RL latency observations

The batch report combines measured task times from each worker. Fork and calibration reports keep distinct workloads separate.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | Workers return raw durations to the parent. Samples are removed before publishing. The parent counters exclude subprocesses. Final physical footprint and RSS were 17,810,032 and 40,517,632 bytes, then 17,826,416 and 40,534,016 bytes. |
| Determinism and branch isolation | Determinism | All eleven pairs of summaries had identical legacy fields. The pooled estimate matched the exact p99.9 on this trace. |
| Security and escape surface | Inputs | Reject extra and missing measurements, negative durations, nonnumbers and values outside the nanosecond range. |
| Cross platform parity | Platforms | Tested on macOS arm64. The existing native fixtures depend on local paths and Darwin memory APIs. Linux was not run. |
| Compiler tier compatibility | Compiler | The release Rust helper and the two existing clang host fixtures built successfully. Guest compilers are unchanged. |
| Api and abi stability | API | Existing fields remain available. New histogram fields have explicit units and sample counts. |
| Hot path latency impact | Time | Building an entire 4,096-item report added about 4.78 ms at the median. The outer process time can also increase with the larger worker payload. Individual task timing ends first. Warm p50 / p95 / p99 were 1,750 / 2,875 / 2,875 ns, then 4,780,958 / 14,195,334 / 14,195,334 ns. Throughput was 530954.66 and 172.71 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Four tests passed.
- All 4,096 task times and 25 samples at each of four branch widths passed.
- The Node output contained all 512 measurements and the correct maximum.
- Twelve baseline issues remain. No new diagnostics.
- The new Python files passed Ruff.
- The three new Python files passed formatting.
- The eight-group validation passed.

Functional checks covered the native batch and fork cases and one Node worker protocol. The load test and full competitor suite were not run. There are twelve pre-existing lint findings in the three older scripts.
