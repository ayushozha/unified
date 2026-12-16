# RT-15d · Measure Forge episode latency

The Forge C and Rust runners measure individual guest calls. They keep separate histograms for compilation and the regular evaluation. Rust also includes whole checkpoint sweeps and reports the linked engine version.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | Eight bytes of raw time per episode. Rust combines private worker vectors after shutdown. The printed memory readings are sampled process peaks. Final physical footprint and RSS were 353,731,904 and 362,217,472 bytes, then 355,140,904 and 363,626,496 bytes. |
| Determinism and branch isolation | Determinism | Fourteen Rust runs agreed on all non-timing checkpoint fields. The million-call C output matched the archived hash, solved count and substeps. |
| Security and escape surface | C interface | The caller owns both arrays. The API rejects invalid lengths, null pointers and short output buffers. It expects valid native allocations. No guest pointers cross this interface. |
| Cross platform parity | Platforms | Tested on macOS ARM. Native Linux targets were not exercised. |
| Compiler tier compatibility | Compiler | Rust and clang release builds use local engine libraries. The two measured Rust paths use the vendored alpha.4. The previous hardcoded label was wrong. |
| Api and abi stability | API | Existing numeric keys remain available. Build the C runner with the static histogram library. Historical checked-in binaries and reports are unchanged. |
| Hot path latency impact | Time | Median elapsed time increased 1.01 percent in the warm-cache sample. These are complete fresh processes, including setup and recording. Six warm runs per path are insufficient for stable tail conclusions. Warm p50 / p95 / p99 were 216,860,750 / 220,889,333 / 220,889,333 ns, then 219,043,167 / 226,925,625 / 226,925,625 ns. Throughput was 4.64 and 4.55 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Original source compiled against the same vendored engine. The older runner does not call the HDR dependency.
- The v8 Rust runner built and reported alpha.4.
- The compatibility build reported 7.5.0 and the right count.
- Buffer limits, zero count, overflow, nonfinite durations and missing tails passed.
- One million samples and ordered percentiles passed.
- The hash 0x32f087e190188251, 222,797 successes and 327,156,945 physics substeps matched.
- All five library tests passed.
- Strict Clippy passed.
- Ruff passed.
- Formatting passed.
- The two sets of 114,688 Rust episode outputs matched. All seven instrumented runs reported the right counts.
- No new-line warnings. Each runner still has nine warnings on other lines.

The C runtime and the older version 7 Rust checkout must already be installed. Measured elapsed times use one engine and one guest. The full training sweep was not measured. The C and Rust historical result files were not overwritten. Both runners reported nine Clippy warnings outside the changed lines.
