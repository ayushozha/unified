# RT-15e · CLI latency reporting

The world command now shows observed counts and HDR estimates alongside its exact ranks. All runner families use the same pure Rust implementation.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | Median sampled peak physical footprint and RSS were 9,208,408 and 50,053,120 bytes seeded, then 9,011,872 and 50,446,336 restored. Two millisecond sampling can miss short peaks. |
| Determinism and branch isolation | Determinism | Every seed and restore run returned the expected observation, reward, step and flags. Both output digests matched. |
| Security and escape surface | Validation | Bounded iteration counts and guest errors remain enforced. Reject duration overflow. Short samples keep legacy order statistics but carry null in unresolved histogram fields. |
| Cross platform parity | Platforms | The native CLI and fixtures ran on macOS ARM. Linux was not timed for this change. |
| Compiler tier compatibility | Compiler | Both Forge targets and OmniWorld passed locked checks after moving the computation to the private Rust SDK library. No guest backend changed. |
| Api and abi stability | API | Existing exact values and keys remain. The CLI adds latency_hdr after guest execution. The other runners keep their existing adapter APIs. |
| Hot path latency impact | Time | The seeded and restored debug processes had median end-to-end times of 234.59 ms and 169.30 ms. Each process measured 10,000 steps. These paths differ in initial state loading and do not measure instrumentation overhead. RT-15a, RT-15c and RT-15d cover that cost. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Three core tests passed.
- Four CLI integration tests passed including both sides of each tail cutoff.
- After linking the pinned test files, 69 passed. One authenticated upload test was ignored. The first run had one missing fixture.
- Four tests passed.
- 28 tests and one doctest passed. One timing experiment was ignored.
- CLI Clippy passed. Dependencies emitted existing warnings.
- Library Clippy passed.
- CLI target checks passed.
- Both conversion tests passed.
- The C buffer checks passed.
- Native OmniWorld still compiles.
- Forge v7 still compiles.
- Forge v8 still compiles.
- Five WLK reporting tests passed.
- Four pooled timing tests passed.
- Ruff passed on the new script.
- No new issues. Three prior findings remain.
- Fourteen verified 10,000-step processes passed.

These are local debug measurements. All runner families compile. Full parallel scenario and competitor comparisons were not repeated. One upload test needs credentials. The SDK creation timing experiment is opt-in.
