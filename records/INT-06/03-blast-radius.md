# INT-06 · Persistent WASIX Python notebooks for Prime

WasmerPythonEnv supplies an isolated offline Python namespace per rollout. Cells share state inside the guest. Cancellation interrupts the native command and joins its owner. User errors remain visible to the model while infrastructure failures stop the rollout.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Session ownership | Cleanup interrupts the pending command and joins the owning thread. A running guest was cancelled during a 30 second wait and cleanup completed within the test timeout. Final physical footprint and RSS were 729,351,848 and 889,274,368 bytes, then 907,593,720 and 1,149,566,976 bytes. |
| Determinism and branch isolation | Private notebooks | Concurrent model transcripts retained distinct values. A syntax error, division by zero and an oversized cell allowed recovery without losing earlier state. |
| Security and escape surface | Guest execution | Only source text is exposed to the model. The worker and counters are overwritten by trusted state. Display strings are produced inside the WASIX guest. |
| Cross platform parity | Platform | Measured on macOS arm64 with Python 3.12.13. Linux x86_64 and arm64 were not run. |
| Compiler tier compatibility | Compiler | Optimized AGT-25a release module with current Python sources. No code generation or compiler changes. |
| Api and abi stability | API | Adds the Verifiers 0.3.1 classic adapter and a cell method. The original feed uses the same request shape. No C or WASIX changes. |
| Hot path latency impact | Latency | Prime added 49.042 microseconds to the warm median. Startup plus the first cell took 1.696 s directly and 1.580 s through Prime. The small sample included a direct 6.53 ms outlier. Warm p50 / p95 / p99 were 109,375 / 451,125 / 6,529,458 ns, then 158,417 / 264,500 / 347,167 ns. Throughput was 3734.05 and 5830.76 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 8 tests passed with the changed Python package and optimized native module.
- two cells produced 42.
- Ruff passed on the changed Python files.
- Formatting passed on the changed Python files.
- The three sessions on each path returned the expected 63 numbered cell outputs per path with identical digests.
- 25 existing Monty and native cancellation tests passed.

The offline fixture uses real Prime and guest execution with scripted model replies. It does not measure a hosted model or the v1 environment stack.
