# INT-04 · Hugging Face GRPOTrainer environments and rewards

Each TRL rollout gets a fresh Wasmer environment. The trainer reads a cumulative score from each branch. Two real CPU updates reproduced 16 decisions, eight scores and the same LoRA weight change.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory lifetime | Reset releases the old branch. Footprint includes Python and the shared compiled fixture. Peak usage and compression were not sampled. Final physical footprint and RSS were 37,028,536 and 63,995,904 bytes, then 37,094,072 and 64,061,440 bytes. |
| Determinism and branch isolation | Branch isolation | The test checks independent resets, sibling steps and the unchanged template. A failed reset cannot reuse the previous score. |
| Security and escape surface | Tool safety | Only the step function is exposed. Reject actions outside the declared set and reject a nonfinite or failed rollout. |
| Cross platform parity | Platform | Measured on macOS arm64. Neither Linux target was exercised. |
| Compiler tier compatibility | Compiler tiers | Used the optimized native module from AGT-25a with the new Python sources. No compiler tier or code generation changed. |
| Api and abi stability | API | Additive Python integration requires the Gym extra. The environment factory in TRL is experimental. The C and WASIX interfaces are unchanged. |
| Hot path latency impact | Turn latency | The additional JSON and score work cost 2.042 microseconds at the median. The p99 was slightly lower in this run. Warm p50 / p95 / p99 were 7,500 / 9,875 / 16,375 ns, then 9,542 / 11,958 / 14,584 ns. Throughput was 126076.06 and 101010.86 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 22 tests passed with the changed Python package and optimized native module.
- two decisions, total reward 1.
- Ruff passed on the changed Python files.
- Formatting passed on the changed Python files.
- All 1,799 observation and reward pairs matched per path across seven episodes. The training check recorded a mean return of 1.125 and unchanged base weights.
- A real CPU GRPO update changed the trainable weights and preserved the frozen base.
- All 16 actions, eight returns and final weights matched.

The two-action episode tests the GRPOTrainer connection on CPU. No claim about general tool parsing, PPO, ChronoLab outcomes or model quality.
