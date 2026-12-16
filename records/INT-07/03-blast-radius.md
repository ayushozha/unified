# INT-07 · Gymnasium scalar and vector environments

Optional Python adapters expose metered scalar Wasm guests through Gymnasium Env and VectorEnv with explicit masked resets, seeding and stop flags.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | The adapter copies observation arrays before returning them. Close releases the world or pool. | Callers modified the output and reset selected lanes without changing others. Median final physical footprint and RSS were 29,016,760 and 64,765,952 bytes, then 30,032,664 and 65,732,608 bytes. |
| Determinism and branch isolation | Scalar seeds expand in index order. A missing seed selects zero. | Gymnasium check_env, a time-limit wrapper and vector parity passed. |
| Security and escape surface | Action and seed checks precede guest execution. | Invalid masks, out-of-bounds actions, negative and overflowing seeds, a late-lane trap and post-close calls were exercised. |
| Cross platform parity | Optional pure Python adapters use the local native wheel. | macOS arm64 with Gymnasium 1.1 and 1.4 tested. No Linux device tested. |
| Compiler tier compatibility | These classes do not change compilation. | Underlying guests were compiled with Cranelift. |
| Api and abi stability | Base wheel stays dependency-free. Gymnasium is an optional extra. | The base package loaded without Gymnasium. Both new classes ran against installed Gymnasium. |
| Hot path latency impact | Eight seeded environments execute one step per vector. | Ten fresh processes matched 41,040 transitions. Observed vector throughput increased by about 20%. Warm p50 / p95 / p99 were 138,459 / 180,292 / 320,291 ns, then 115,792 / 158,208 / 210,375 ns. Throughput was 6,806.93 and 8,183.79 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 23 tests passed against the installed CPython 3.12 wheel.
- 23 Python tests passed on the minimum version, CPython 3.11.
- 23 Python tests passed against the same wheel on CPython 3.14.
- The Python guide ran against the installed package.
- All 15 Rust integration tests passed.
- The Rust guide passed as executable documentation.
- Both crates checked successfully.
- Both crates passed lint with warnings denied.
- Strict Rust documentation build passed.
- 23 tests passed on the minimum Gymnasium version.
- Base package imports with no optional dependencies.
- The vector and scalar guide passed.
- 5,130 full vector steps matched an independent digest.

The adapters serve integer action and observation modules without rendering. Autoreset is disabled. A missing seed uses zero. The existing OmniWorld benchmark is unchanged.
