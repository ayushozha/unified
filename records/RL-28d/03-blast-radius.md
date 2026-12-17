# RL-28d · Tau-bench transcript replay in a private Python guest

Load the pinned retail and airline test environments with separate agent and simulator views. Use recorded simulator replies to reconstruct the task from a clean database and grade complete transcripts.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | Bound input and batch sizes before grading. Scope the guest to a single host context and take separate start and live samples. The readings include client and guest workload. Final physical footprint and RSS were 405,849,240 and 690,634,752 bytes, then 415,122,608 and 696,369,152 bytes. |
| Determinism and branch isolation | Isolation | Expose setup and simulator views separately. A trusted controller must validate and attach recorded user replies. Reject unfinished transcripts on grade. |
| Security and escape surface | Security | Use the pinned simulator and task state in a fresh offline guest. Require strict field names, bounded inputs and complete episodes. Keep target actions and the user brief outside the public setup response. Check source sizes and hashes before use. Keep downloaded inputs and references outside the repository. |
| Cross platform parity | Platform | Run local macOS ARM64 with the installed Python SDK and WASIX CPython. Network preparation and scoring are separate. No hosted leaderboard submission. |
| Compiler tier compatibility | Compiler | Use the existing validation image and guest interpreter. No compiler changes or native execution of model output. |
| Api and abi stability | Compatibility | Provide a standalone JSON interface. Keep revision and split definitions explicit. The simulator view remains separate from the agent view. |
| Hot path latency impact | Latency | Compare consuming a transcript prefix and replaying the completed transcript with checking the completed transcript once. Each pass uses the same actions. Five warm samples per process. Warm p50 / p95 / p99 were 1,022,538,083 / 1,029,103,291 / 1,029,103,291 ns, then 583,398,834 / 642,842,292 / 642,842,292 ns. Throughput was 0.99 and 1.68 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 18 tests passed. The replay tests covered booking, exchange, transfer, terminal messages, repeat isolation, missing answers, malformed transcripts and domain boundaries.
- Ruff passed.
- Formatting passed.
- The incremental and complete transcript paths matched on ordered tool outputs, stops and reward for six retail transcripts each. A missing exchange received zero credit.

The adapter checks supplied transcripts from the original Tau-bench test environments. Its fixture has a calculator call and a response, with no exchange. The expected reward is zero. It does not generate user messages or establish a live model pass rate.
