# INT-02b · Bound independent host calls from integer loops

Calculate ordered arguments with Wasm and check a fresh grant per feed. Keep result-dependent programs in WASIX.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | The prepared stream uses at most 16 pages. An independent four MiB cap covers serialized numeric transcript payloads. Measurements here count the driver only, excluding subprocesses. Final physical footprint and RSS were 30,933,532 and 44,490,752 bytes, then 21,807,728 and 44,687,360 bytes. |
| Determinism and branch isolation | Isolation | Snapshot loop arguments in a new world. Test input mutation during dispatch, grant rebinding, failure position and revocation. |
| Security and escape surface | Security | Validate grants before execution. Refuse insufficient credit for a batch before dispatch and recheck time, cancellation and bytes on every call. The tester exercises the exact limit, overflow and a large integer range. |
| Cross platform parity | Platform | Measured the official input under CPython 3.14 on ARM64 macOS. Use little-endian i64 fields and unpack from a read-only snapshot. |
| Compiler tier compatibility | Compiler | Only the existing integer subset can produce arguments. Index arithmetic and writes run in a metered program with fixed memory. No Wasmer compiler changes. |
| Api and abi stability | Compatibility | The default allowance remains 63 exchanges. The opt-in maximum is 4,096 including feed requests. WASIX keeps its original bound. |
| Hot path latency impact | Latency | Time fresh checkout, 1,000 callbacks and release through both Python APIs. Keep startup and the first checkout separate. Warm p50 / p95 / p99 were 14,488,292 / 16,859,917 / 22,258,583 ns, then 3,236,125 / 3,904,625 / 3,943,916 ns. Throughput was 67.74 and 300.6 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- The isolated SDK copy completed the full local suite. 190 passed, 11 skipped.
- Ruff passed.
- Formatting passed.
- Result equality, latency, throughput and host process memory were recorded in the experiment.

The Python worker and the original Rust harness are separate comparisons. Callback state remains external and effects already issued cannot be rolled back.
