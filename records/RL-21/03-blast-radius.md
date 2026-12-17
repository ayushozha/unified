# RL-21 · Retain two earlier states for one bounded recovery attempt

Store up to two pre-command snapshots in a rolling window. If all eight terminal grades are equal below full reward, try one more group from the nearest retained healthy prefix. Keep the original attempts for reporting.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | The two additional optional handles in the worker are initially empty. Replacing a ring entry releases the prior snapshot. Release all retained history after a group and check cleanup across episodes. Worker readings are separate from the learner. Final physical footprint and RSS were 2,585,136,128 and 2,649,489,408 bytes, then 2,586,266,624 and 2,650,587,136 bytes. |
| Determinism and branch isolation | Isolation | Every retained state has a known depth. Only a prefix without a rejected command is eligible. Retry lanes use a disjoint random stream. A fresh opening clears all saved handles. |
| Security and escape surface | Security | A missing or invalid grade is a failed operation. The controller cannot convert a crashed guest or a broken pipe into a training reward. Intentional failure fixtures are confined to the benchmark. |
| Cross platform parity | Platform | This run exercises local pipes and CPU inference on macOS arm64 only. |
| Compiler tier compatibility | Compiler | The release worker uses the original validated guest binary. Two more optional handles are the only Rust change. No compiler change was required. |
| Api and abi stability | Compatibility | Workers advertise their capacity. Ordinary flat and tree runs continue to use nine slots. A retry requires eleven. Existing replay and cross-episode tests still pass. |
| Hot path latency impact | Latency | One measurement includes the forced failure, all private grades and eight newly sampled continuations. Restart replays one healthy inspection after rebuilding the guest. Three warm samples per process. No optimizer step is timed. Warm p50 / p95 / p99 were 7,570,978,792 / 8,470,383,792 / 8,470,383,792 ns, then 7,650,628,334 / 8,569,916,875 / 8,569,916,875 ns. Throughput was 0.13 and 0.13 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Optimized binary built.
- Nine unit tests and one fleet test passed. 29 ignored tests were not run.
- No new diagnostics. 43 existing locations.
- Passed.
- 34 passed including recovery with a real update, all slots, teardown and replay.
- Ruff passed.
- Formatting passed.
- All original and retry transcripts and grades matched the restart control.

The first attempt is deliberately constrained to reproduce failure. Results do not estimate the natural rate of failed groups. A retry consumes more work than discarding the original.
