# CHK-10a · Measure complete model trees with live ancestors

Verified three tree depths and three widths with real fitted Python objects, guest storage and uncommitted accounting. Recorded memory through explicit store cleanup and timed both clean and modified restorations.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | At 16 live children, the average physical increase was 17.87 MiB per fresh child and 48.33 MiB after an update and validation. The matching RSS deltas were 17.86 and 48.26 MiB. Host compression was present during the study. The median below is across three widths. Final physical footprint and RSS were 638,059,744 and 713,474,048 bytes, then 893,814,704 and 968,736,768 bytes. |
| Determinism and branch isolation | Isolation | The root and all 36 parents matched. Repeating the next action recovered each descendant digest. At widths 4, 8 and 16 every child retained a distinct update. Live counts returned to the parent after each tree. |
| Security and escape surface | Security | The measurement uses pinned guest modules and explicit test code. The runner bounds branch counts and observed memory growth. It does not grant any additional guest access. |
| Cross platform parity | Platform | The measurement uses macOS arm64 memory APIs. Linux arm64 and x86_64 require their own measurements and cannot inherit these results. |
| Compiler tier compatibility | Compiler | The native test uses the current engine configuration and locked guest image. Compiler tier selection is unchanged. |
| Api and abi stability | Compatibility | New code runs in test mode only. Public SDK, C and WASIX interfaces are unchanged. |
| Hot path latency impact | Latency | Restoring a changed child takes longer than restoring a fresh one. At width 16 batch release plus reclaim took 2.583 seconds. The nested medians of 1.795 ms to save and 2.240 ms to restore miss the design targets. Only 25 warm samples per restore type. Warm p50 / p95 / p99 were 726,792 / 962,958 / 984,708 ns, then 1,802,375 / 2,387,958 / 2,529,083 ns. Throughput was 1366.84 and 539.86 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- All three depths completed in one process. Each state and its next continuation matched.
- Eight unit tests and one integration test passed.
- No new diagnostics in the changed lines.
- Rustfmt passed on the changed modules.
- Ruff checks passed.
- Formatting passed.
- Verified all tree digests and all 28 live child restorations.

The run stops at 16 retained children. Compression occurred across the machine. The measurements cannot establish absolute saturation or a service p99 bound. Whole-batch reclamation remains expensive.
