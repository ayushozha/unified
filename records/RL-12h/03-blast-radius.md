# RL-12h · Keep one live incident worker across rollout groups

An optimized local worker supports bounded JSON lines, a shared prefix and eight simultaneous saved continuations. A separate private Store grades terminal states. The Python client reaps stalled or broken children.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | The worker holds one clean initial state, one private grader and up to nine immutable user snapshots. Replacement, release and opening another incident remove stale handles. Memory metrics cover the worker only. System pressure counters include other processes. Final physical footprint and RSS were 957,810,344 and 1,101,889,536 bytes, then 952,583,824 and 1,096,679,424 bytes. |
| Determinism and branch isolation | Isolation | Saved handles retain the terminal flag together with the guest. Opening another case clears every handle. Terminal tools are refused and restored active lanes can continue. Private grades are for the trusted trainer only. |
| Security and escape surface | Security | There is no network endpoint. Policy text enters as an argument to one turn, never as trainer control messages. Frames are bounded before JSON decoding. The controller times out, kills only its own failed child and surfaces a separate worker error. |
| Cross platform parity | Platform | This worker was exercised on macOS arm64 with nonblocking local pipes. Linux arm64 and x86_64 remain unmeasured. |
| Compiler tier compatibility | Compiler | Both paths run the same optimized binary, unmodified guest and validated wheel mounts. No new backend or compiler feature was required. |
| Api and abi stability | Compatibility | The new command line switch returns before the benchmark entry point. The verification fixture and private scoring code are now shared by tests and the worker. Other CLI modes remain available. |
| Hot path latency impact | Latency | Warm branch time includes the private verification and all its communications. The shared prefix is charged in the whole group figures. Each path has 23 warm samples. Startup and model inference are excluded. Warm p50 / p95 / p99 were 325,271,000 / 350,731,667 / 360,755,750 ns, then 232,206,000 / 239,274,417 / 247,094,458 ns. Throughput was 3.02 and 4.29 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Optimized release binary built.
- 14 passed including the live worker, broken replies, timeouts and failed startup.
- Nine unit tests and the fleet integration test passed.
- No new diagnostics on changed lines.
- Rustfmt passed.
- Ruff passed.
- Formatting passed.
- All paired responses and grade digests matched.

Eight continuations are evaluated serially in a local process. Group throughput measures rollout and grading work. There is no neural network forward or backward pass in this measurement.
