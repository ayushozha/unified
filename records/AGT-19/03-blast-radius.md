# AGT-19 · Cumulative agent spending

Rust and Python can attach a shared fuel and guest-call allowance. Branches, resets, traces and retries charge the same account.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | The ledger is a small shared host object outside rewindable guest memory. Execution holds one lock per agent. | Eight concurrent branches competed for one credit and exactly one succeeded. Median final physical footprint and RSS were 15,647,320 and 48,496,640 bytes, then 15,647,320 and 48,480,256 bytes. |
| Determinism and branch isolation | The ledger survives rollback. Pools with one agent use a single worker in index order. | A three-lane batch with two calls failed on lane two. Retrying failed on lane zero. Both indices count from zero. |
| Security and escape surface | Reserve fuel before execution. A trap can precede a metering point, so the granted allowance is spent in full. | Fuel exhaustion and traps rolled back guest state without refunding work. Signature errors incurred no guest call. |
| Cross platform parity | Use only standard Rust synchronization primitives. | macOS arm64 verified. Other native hosts untested. |
| Compiler tier compatibility | Use Wasmer instruction metering to settle successful calls. | Cranelift exercised actual loops and guest writes. |
| Api and abi stability | Optional host accounts leave unbudgeted worlds independent. No budget can be replaced on an attached world. | 24 Rust tests, the guide and 36 tests in each Python environment passed. |
| Hot path latency impact | The additional ledger raised median time from 13.4 to 14.1 microseconds in this run. | Outputs matched. Each limited process rejected the next call after 1,025 successful steps. Warm p50 / p95 / p99 were 13,375 / 17,292 / 23,000 ns, then 14,083 / 17,667 / 23,541 ns. Throughput was 69,754.29 and 66,672.71 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 36 tests passed against the installed CPython 3.12 wheel.
- 36 Python tests passed on the minimum version, CPython 3.11.
- 36 Python tests passed against the same wheel on CPython 3.14.
- The Python guide ran against the installed package.
- All 24 Rust integration tests passed.
- The Rust guide passed as executable documentation.
- Both crates checked successfully.
- Both crates passed lint with warnings denied.
- Strict Rust documentation build passed.
- 10,250 metered transitions matched their expected digest and each limited trial rejected an extra call.

Fuel is an instruction measure. It does not measure wall time or CPU seconds. The host must maintain its own ledger across process restarts. Traps use their full per-call reservation. Shared accounts serialize admissions.
