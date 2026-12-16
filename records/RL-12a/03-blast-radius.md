# RL-12a · Restore a live analytics stream with native extensions

Added a pinned ChronoLab wheel image and a live rolling model. The native checkpoint loader uses the WASIX parser to recognize missing weak references. The SDK and native tests cover recovery and model state.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | A 25,000-row DataFrame runs under the original memory limit. Verification holds an independent branch and checkpoint. The artifact cache is private to the fixture directory. Final physical footprint and RSS were 487,490,568 and 272,793,600 bytes, then 435,389,472 and 244,367,360 bytes. |
| Determinism and branch isolation | Determinism | After rollback and two full restores, the transaction, rolling window, generator, normalization statistics, model coefficients and demand tree matched their reference state. |
| Security and escape surface | Imports | The production metadata parser recognizes weak flags only for the requested namespace and symbol. Malformed, ambiguous or missing declarations do not receive an address. No host imports were added. |
| Cross platform parity | Platform | Tests ran on macOS arm64 under the pinned WASIX runtime. Linux behavior is unverified. |
| Compiler tier compatibility | Compiler | The existing optimized native engine compiled the pinned modules. Eight dead-code warnings come from the planner-only WASIX dependency. The other compiler tiers were not run. |
| Api and abi stability | API | The existing bridge remains the default. The optional image argument requires a valid bundle name. No public guest ABI changed. |
| Hot path latency impact | Cost | Timing includes rebuilding or restoring the live stream and advancing one training batch. Only twelve warm samples per mode were captured. The separate fidelity test missed both raw checkpoint targets. Warm p50 / p95 / p99 were 101,075,041 / 357,976,375 / 357,976,375 ns, then 67,768,875 / 144,071,834 / 144,071,834 ns. Throughput was 7.64 and 12.22 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Verified the pinned wheel archives and CPython WebC.
- Staged a separate full package mount.
- Nine tests passed including transaction rollback, rollover, an empty training batch and package integrity.
- Seven unit tests and one fleet integration test passed. Two cover weak, strong, missing or ambiguous importer metadata.
- A parent and child remained independent and two rewinds reproduced both fitted states.
- Seven additional fixture tests passed.
- No Clippy diagnostics on added lines in the OmniWorld crate.
- Ruff passed.
- Formatting passed.
- All 13 continuation fingerprints matched. The median warm reset and update cost 101.08 ms when rebuilding and 67.77 ms when restoring.

This is the live analytics component. The full multi-turn scenario, private verifier and training updates are separate work. Two observed rewind times of 1.57 and 1.64 ms both exceeded 40 microseconds. Startup cost and repeated training must be measured independently.
