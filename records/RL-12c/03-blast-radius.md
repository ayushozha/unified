# RL-12c · Run the model and ledger through twelve numerical actions

Each action advances the stream and updates orders, costs, model state and a four-turn chargeback queue. The world exposes 32 bounded observations and reports a distinct state for lost equity and a full horizon.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | The fixed 146-byte reply contains 32 finite float32 values, flags, turn, equity and reward. Test images include the public modules as immutable files. Physical footprint was similar. Median RSS differed by 191.44 MiB. Compression occurred during seven of the eight processes. The following readings are medians across four processes per mode. Final physical footprint and RSS were 484,508,728 and 330,514,432 bytes, then 484,901,932 and 531,251,200 bytes. |
| Determinism and branch isolation | Isolation | Rewinding a 24-turn trajectory restored the action sequence and all subsequent fitted state. An invalid byte before replay did not consume a turn. |
| Security and escape surface | Security | Reject booleans, malformed bytes, invalid indices, nonfinite observations and steps after completion. Operations on public guest state do not implement a private reward verifier. |
| Cross platform parity | Platform | The frame uses explicit little-endian sizes. The native WASIX guest ran on macOS arm64. Linux x86_64 and arm64 were not exercised here. |
| Compiler tier compatibility | Compiler | The byte and text paths shared a pinned guest, engine and models. No compiler defaults changed. |
| Api and abi stability | Compatibility | The existing 16-input workload remains available. This environment implements the same five-value transition shape used by the SDK, with its own observation size. |
| Hot path latency impact | Latency | Four sequential pairs alternated which path went first. Each mode measured 92 warm calls. Text had lower median latency and higher p95. One pair reversed the median order. The sample p99 is the maximum. Includes observations and a 500-row update, excluding policy inference. Warm p50 / p95 / p99 were 21,732,833 / 96,807,541 / 187,997,959 ns, then 34,813,167 / 57,934,459 / 86,922,959 ns. Throughput was 30.09 and 25.85 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 61 host tests passed, including two full frame rotations, delayed collection and early termination.
- Eight unit tests and the fleet integration test passed.
- No new diagnostics on changed lines.
- Rustfmt passed.
- Ruff checks passed.
- Python formatting passed.
- The native guest matched the full trajectory after rewind.
- Eight alternating guest processes verified all 192 transitions.

The fixed action order is a correctness check. This step does not establish convergence, private grading or a latency guarantee.
