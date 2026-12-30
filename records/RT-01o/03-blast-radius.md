# RT-01o · Native memory bounds warnings

Moving warning formatting into cold functions reduced a 24-byte read from 1.878 to 1.595 ns on main (15.08%) and from 1.934 to 1.597 ns on the combined build (17.45%). Across the 12 Wasmer memory tests, 8 wins, 0 losses, 4 unclear against main and 9 wins, 0 losses, 3 unclear for the combined build against its parent.

The combined build beat alpha 5 on eight of twelve official memory cases with four inconclusive and no clear loss. The 256-byte read was 6.116 ns against 6.047 ns on alpha 5. Its difference was inconclusive, as were both frame copies and the 4,096-byte write. The 4,096-byte write point estimate rose 5.66% against the combined parent, also inconclusive.

The isolated 24-byte read experiment passed. The pre-existing Singlepass failure keeps the overall gate closed. Local engine code 0a781b06 and tests cfdc2d3a use base 2cff8de2. In the optimized arm64 drivers the 24-byte read inside MemoryBuffer::read executed 25 instructions instead of 34. The local read frame fell from 224 bytes to 16 and the write frame fell from 224 bytes to 64 in both pairs. All 139 instructions in read_large matched after normalizing branch addresses.

## Checked copies

Each row compares four alternating processes per side on macOS arm64. Each process uses the original Cranelift Criterion driver with 48 samples. All four confidence interval comparisons must agree for a win or loss. The two raw memcpy controls are excluded.

| Build | Compared with | Wins | Losses | Unclear | Alignment sweep, faster / slower / unclear |
| --- | --- | ---: | ---: | ---: | ---: |
| Main + RT-01o | Main | 8 | 0 | 4 | 30 / 0 / 2 |
| Main + RT-01o | 8.0.0-alpha.5 | 8 | 0 | 4 | 19 / 0 / 13 |
| Combined + RT-01o | Combined parent | 9 | 0 | 3 | 30 / 0 / 2 |
| Combined + RT-01o | 8.0.0-alpha.5 | 8 | 0 | 4 | 26 / 0 / 6 |
| Main + RT-01o | 8.0.0-alpha.4 | 8 | 0 | 4 | 19 / 0 / 13 |
| Combined + RT-01o | 8.0.0-alpha.4 | 7 | 0 | 5 | 28 / 0 / 4 |

The main pair isolates the new code. The combined pair applies exactly the same source change to the prior candidate with other optimizations. The two release references use the same driver. The unscored alignment sweep has 32 direction and length combinations.

| Operation | Main, ns | Main + trial, ns | Delta vs main | Combined + trial, ns | Delta vs combined | Delta vs alpha 5, combined + trial |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| frame/read | 66812.469 | 66787.047 | -0.04% (unclear) | 65872.886 | -1.42% (unclear) | -1.63% (unclear) |
| frame/write | 65839.063 | 65755.385 | -0.13% (unclear) | 64412.905 | -2.14% (unclear) | +4.94% (unclear) |
| small/read/8 | 1.862 | 1.594 | -14.40% (win) | 1.594 | -14.34% (win) | -15.21% (win) |
| small/read/24 | 1.878 | 1.595 | -15.08% (win) | 1.597 | -17.45% (win) | -14.32% (win) |
| small/read/64 | 2.580 | 2.127 | -17.56% (win) | 2.127 | -18.94% (win) | -17.63% (win) |
| small/read/256 | 5.977 | 5.099 | -14.69% (unclear) | 6.116 | -7.94% (win) | +1.14% (unclear) |
| small/read/4096 | 47.542 | 45.999 | -3.25% (win) | 45.987 | -3.19% (win) | -3.43% (win) |
| small/write/8 | 2.398 | 2.126 | -11.34% (win) | 2.124 | -11.18% (win) | -11.27% (win) |
| small/write/24 | 2.430 | 2.131 | -12.32% (win) | 2.192 | -11.18% (win) | -11.07% (win) |
| small/write/64 | 4.647 | 3.840 | -17.38% (win) | 3.791 | -11.49% (win) | -16.20% (win) |
| small/write/256 | 7.141 | 6.953 | -2.64% (win) | 6.885 | -6.31% (win) | -5.28% (win) |
| small/write/4096 | 56.559 | 55.114 | -2.55% (unclear) | 50.652 | +5.66% (unclear) | -3.78% (unclear) |

[Official comparisons](comparisons.csv) · [Control results](controls.csv) · [All batch percentiles](batches.csv)

## Address placement

Each paired trial was faster for 30 of 32 groups and inconclusive for two. Both improved 24-byte and 256-byte reads at all 192 matched offsets. The median 256-byte reduction was 9.53% in isolation and 13.60% in the combined build. Against alpha 5, the combined trial was faster in 26 groups and inconclusive in six. At 256 bytes, it read faster at 186 of 192 offsets with a 5.24% median reduction. This follow-up does not change the official result.

The original small case uses guest offset 3 and a host vector offset of 1. The host address within an aligned 64-byte block can vary with allocation. The unscored diagnostic fixes the host address modulo 64 at each residue and uses guest residues 0, 3 and 15. It verifies one byte pattern, guards on both sides and a checksum read by a guest function. Each pair uses the same length, operation and residues.

Each comparison covers 192 pairs per length and direction. Each pair uses four passes of nine batches of 10,000 operations. Negative changes mean lower times. A direction is called faster or slower only when its median change is at least 2%, all four pass medians agree, and at least 75% of the pairs agree. These are descriptive thresholds.

| Case | Main + trial vs main | Combined + trial vs combined | Combined + trial vs alpha 5 |
| --- | ---: | ---: | ---: |
| read 8 | -12.49%, 192 lower | -14.54%, 192 lower | -14.65%, 192 lower |
| read 24 | -7.29%, 192 lower | -20.38%, 192 lower | -25.93%, 192 lower |
| read 64 | -10.06%, 192 lower | -10.84%, 192 lower | -14.54%, 192 lower |
| read 256 | -9.53%, 192 lower | -13.60%, 192 lower | -5.24%, 186 lower |
| read 4096 | -2.41%, 191 lower | -2.42%, 192 lower | -1.97%, 189 lower |
| write 8 | -11.06%, 192 lower | -11.10%, 192 lower | -11.16%, 192 lower |
| write 24 | -10.76%, 192 lower | -11.03%, 192 lower | -10.44%, 192 lower |
| write 64 | -15.88%, 192 lower | -15.86%, 192 lower | -15.80%, 192 lower |
| write 256 | -10.63%, 174 lower | -11.71%, 172 lower | -13.15%, 173 lower |
| write 4096 | -1.02%, 190 lower | -1.01%, 190 lower | -0.72%, 184 lower |

[All lengths](alignment.csv) · [Alignment process memory](alignment-memory.csv)

## Successful and rejected requests

In the separate boundary check, all six valid operations got faster and all six failed operations got slower in every pass. On main, exact-end copies saved 0.18–0.61 ns and one-byte overruns cost an additional 0.70–0.88 ns. In the combined pair, valid copies saved 0.17–0.61 ns and overruns cost an extra 0.70–0.86 ns. These times exclude a tracing subscriber.

The separate boundary probe uses 24-byte reads, uninitialized reads and writes on shared and private memory with no tracing subscriber. It compares an exact-end copy to a request one byte over the limit. Each pass takes the median of 25 batches of 200,000 calls after three warmups. Each call checks its return value. The result table reports the median of four paired differences. No workload error frequency or active logging cost was measured.

| Change vs reference | Exact end, ns per call | One-byte overrun, ns per call |
| --- | ---: | ---: |
| Main + RT-01o vs Main | -0.613 / -0.509 / -0.175 | +0.698 / +0.794 / +0.876 |
| Combined + RT-01o vs Combined parent | -0.611 / -0.488 / -0.165 | +0.701 / +0.794 / +0.857 |
| Combined + RT-01o vs 8.0.0-alpha.5 | -0.521 / -0.478 / -0.121 | +0.659 / +0.793 / +0.894 |

The three values in each column show the minimum, median and maximum change across six cases. Each case combines one operation and one memory type. Positive means slower. The sampler can miss short processes, so the process-memory observations for this probe are included only for completeness.

[Error and success comparisons](memory-api-summary.csv) · [Trial medians](memory-api-trials.csv) · [Process observations](memory-api-observations.csv)

## Short-read latency and process memory

The percentiles are from 192 batch averages for a 24-byte read. They do not measure individual copy tails. The last column shows maximum observed process physical footprint and RSS in MiB across the whole official driver.

| Build | Median estimate, ns | Batch p50 / p95 / p99, ns | Footprint / RSS, MiB |
| --- | ---: | ---: | ---: |
| 8.0.0-alpha.5 | 1.864 | 1.848 / 2.087 / 2.137 | 148.41 / 150.28 |
| 8.0.0-alpha.4 | 1.784 | 1.814 / 1.936 / 2.109 | 148.41 / 150.36 |
| Main | 1.878 | 1.817 / 2.095 / 2.112 | 148.41 / 150.33 |
| Main + RT-01o | 1.595 | 1.593 / 1.604 / 1.622 | 148.50 / 150.44 |
| Combined parent | 1.934 | 1.909 / 2.102 / 2.117 | 148.39 / 150.31 |
| Combined + RT-01o | 1.597 | 1.596 / 1.607 / 1.632 | 148.42 / 150.34 |

Peak process physical footprint / RSS in MiB was 148.41 / 150.33 for main and 148.50 / 150.44 for the isolated patch, 148.39 / 150.31 and 148.42 / 150.34 for the combined pair. During the official suite macOS recorded 0 page compressions and 0 swap-outs across the machine. During the alignment suite macOS recorded 0 page compressions and 0 swap-outs across the machine.

[Binary frame sizes](assembly.csv) · [Process samples](process-memory.csv) · [Input digests and protocol](02-experiment-and-benchmark.json)

## Review

- **Memory safety** — Only three integer arguments cross a cold call boundary. There is no new reference, allocation on successful calls, raw memory operation or change in ownership.
- **State isolation** — The helpers have no mutable state. Each existing read and write still has a distinct warning site. Shared and private boundary tests verify exact ends and untouched bytes after refusal. The 64-position host sweep checks both host and guest guard regions.
- **Checked access** — Overflow and range checks still run before guest memory access. The warning receives only the lengths and computed end already exposed by the original message. The added test distinguishes arithmetic overflow from an out-of-range address. The native volatile copy file matches both Wasmer references and each Unified build.
- **Cross-platform results** — Only native sys memory is affected. Page alignment is independent of the formatting code. Combined Linux ARM64 guest, 219 passed, 0 failed, 0 ignored. Linux x86_64 guest, 219 passed, 0 failed, 0 ignored. Each ran 20 suites under QEMU including the memory tests. These are correctness checks. Native Linux speed remains unknown.
- **Compilers** — Cranelift, LLVM and Singlepass use the same native memory checks. The patch does not touch code generation. Combined macOS Cranelift engine and VM, 467 passed, 0 failed, 0 ignored. Selected engine suites under LLVM, 200 passed, 0 failed, 0 ignored. Singlepass, 199 passed, 1 failed, 0 ignored. Singlepass failed host_functions_fail_with_their_own_error at emitter_arm64.rs:3042 on main, the combined parent and the combined trial. Main also failed table_copy and table_fill, which already passed in the combined parent. Both new memory tests passed even on Singlepass. Timing used Cranelift.
- **API and ABI** — Each private helper keeps the message, target and warning level. Source line numbers move. No signature, ABI, exported symbol or state layout changed. A scoped subscriber verified the messages, three events, level, module target and distinct read callsites. The engine index still counts 1,498 public functions.

Main memory suite with engine unit tests, 63 passed, 0 failed, 0 ignored. The isolated patch in the same suite, 65 passed, 0 failed, 0 ignored. Combined build with the patch across engine and VM, 467 passed, 0 failed, 0 ignored.

Additional combined checks cover the 96-test async subset, 189 SDK tests and both Linux guests. Each guest passed 138 executor and 86 dynamic-linking tests. Two executor and one linking test were ignored on each architecture. These sets overlap other checks.

## Reproduce or roll back

The replay needs the frozen local bundle. Set UNIFIED_PERF_ROOT to relocate it. Run one study at a time. The results go to a fresh directory beside that bundle.

    bash records/RT-01o/reproduce.sh --check-inputs
    bash records/RT-01o/reproduce.sh

To reverse only the engine change on the local branch, keep the tests and run

    git revert --no-edit 0a781b06
