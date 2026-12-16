# INT-03 · veRL branchable tool and reward manager

veRL now resolves an isolated numeric tool and a reward manager. Hosts can fork tool sessions and replay a decoded list of actions independently of reported model scores.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | The host caps the number of live branches. Release drops the stored branch. Workers stage a private fork and cannot republish a released branch. Final physical footprint and RSS were 345,048,288 and 442,417,152 bytes, then 345,179,360 and 442,613,760 bytes. |
| Determinism and branch isolation | Transactional state | Tests covered sibling divergence, malformed sequences, competing writers, cancelled writes and release followed by ID reuse. |
| Security and escape surface | Authority | Only the host selects the guest, limits and seed. The scorer replays integer actions independently. A failed guest propagates an error rather than a zero score. |
| Cross platform parity | Platform | Local CPU on macOS arm64. Neither Linux target nor a distributed cluster was measured. |
| Compiler tier compatibility | Compiler tiers | Release native extension from AGT-25a with the current Python adapter. No compiler changes. |
| Api and abi stability | API | Targets veRL 0.10.0 on Python 3.11 or 3.12. Registered as wasmer with the upstream reward loop. No C or WASIX change. |
| Hot path latency impact | Turn cost | Including executor handoff and JSON parsing raised the warm median by 52.375 microseconds. Warm p50 / p95 / p99 were 6,750 / 8,250 / 12,291 ns, then 59,125 / 102,208 / 145,334 ns. Throughput was 142546.06 and 15254.3 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 7 tests passed with the changed Python package and optimized native module.
- parent reward 1 and child reward 4.
- Ruff passed on the changed Python files.
- Formatting passed on the changed Python files.
- All 1,799 ordered step replies matched per path. All seven cumulative rewards and loader, concurrency and tensor tests passed.

CPU integration only. Ray reported a deprecation warning for a dependency import. Model generation and distributed GPU training were not exercised.
