# SDK-18 · Private step diagnostics

The SDK compares snapshots with the active world and traces actions lazily on a fork. Counters and stop flags contribute to equality.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Hold the fork and one prior snapshot per step. Iteration avoids retaining a complete history. | A generator supplied actions one by one and was never advanced after an error or stop. Median final physical footprint and RSS were 15,696,472 and 48,463,872 bytes, then 15,909,464 and 48,709,632 bytes. |
| Determinism and branch isolation | Check memory, globals and host episode state. The original branch does not advance. | Repeated zero-action steps had identical guest state and different episode positions. Rewind restored equality. |
| Security and escape surface | Private globals can contain sensitive guest values. No remote transport is added. | Foreign program snapshots were rejected. Failed steps produced an unchanged-state report. |
| Cross platform parity | The underlying inspector is unchanged. | macOS arm64 and three Python versions passed. Linux untested. |
| Compiler tier compatibility | The inspector is independent of compilation and may show metering globals. | Cranelift guests exercised growth, zeroed chunks and failure rollback. |
| Api and abi stability | The diagnostic calls are opt-in. Normal execution invokes no additional scans. | 21 Rust integration tests and 33 tests per Python version passed. |
| Hot path latency impact | Scanning the full page and producing a Python report roughly doubled median step latency. Use only for inspection. | The trace and ordinary branch emitted identical results. Warm p50 / p95 / p99 were 13,750 / 17,416 / 30,417 ns, then 27,750 / 34,208 / 59,167 ns. Throughput was 66,535.13 and 33,868.85 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 33 tests passed against the installed CPython 3.12 wheel.
- 33 Python tests passed on the minimum version, CPython 3.11.
- 33 Python tests passed against the same wheel on CPython 3.14.
- The Python guide ran against the installed package.
- All 21 Rust integration tests passed.
- The Rust guide passed as executable documentation.
- Both crates checked successfully.
- Both crates passed lint with warnings denied.
- Strict Rust documentation build passed.
- 10,250 plain and inspected transitions produced matching SHA-256 results.

This inspection walks committed memory. Diagnostic records may include private globals. The trace handles scalar steps and stops after the first error or stop flag.
