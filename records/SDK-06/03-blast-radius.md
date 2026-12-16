# SDK-06 · Transactional scalar episode transitions

Rust and Python can step a guest with separate termination and truncation. Seeded resets and transitions commit only after successful validation. Rewind restores the episode position and stop flags.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Temporary branches share immutable checkpoints and are discarded after rejection. | The failed transition left the original guest bytes intact. Median final physical footprint and RSS were 15,778,392 and 48,005,120 bytes, then 15,794,776 and 48,021,504 bytes. |
| Determinism and branch isolation | Snapshot and fork preserve terminal status and episode position. | Both stop conditions, seeded reset and rewind to active or finished episodes passed. |
| Security and escape surface | Finite rewards and binary flags are mandatory. Raw numeric calls remain a separate low-level facility. | A trap, failed reset, invalid flag, malformed export and NaN reward left the episode unchanged. |
| Cross platform parity | No new platform calls. | macOS arm64 passed on Python 3.11, 3.12 and 3.14. Linux x86-64 and arm64 not run. |
| Compiler tier compatibility | Wasm is compiled by the same metered Cranelift runtime. | Real multi-result programs exercised the guest protocol. |
| Api and abi stability | Python returns five values for a step and two on a seeded reset. Plain reset remains available for modules without a reset export. | Both SDKs and the standalone wheel passed all tests. |
| Hot path latency impact | Compare raw calls against structured step validation using the same guest. | Both modes matched the expected digest. Warm p50 / p95 / p99 were 15,791 / 21,375 / 75,667 ns, then 14,416 / 34,500 / 78,250 ns. Throughput was 53,958.09 and 55,262 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 16 tests passed against the installed CPython 3.12 wheel.
- 16 Python tests passed on the minimum version, CPython 3.11.
- 16 Python tests passed against the same wheel on CPython 3.14.
- The Python guide ran against the installed package.
- All 12 Rust integration tests passed.
- The Rust guide passed as executable documentation.
- Both crates checked successfully.
- Both crates passed lint with warnings denied.
- Strict Rust documentation build passed.
- 20,490 transitions matched the ordered independent digest.

This is the scalar host SDK protocol. Full Gymnasium Env and VectorEnv compatibility is tracked separately under INT-07. Direct call bypasses episode bookkeeping.
