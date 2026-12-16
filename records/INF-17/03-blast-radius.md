# INF-17 · Offline comparison of recorded episodes

The installed wasmer-rl verify-parity command replays JSON lines locally, reports counts and identifies the first divergence.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Limit each input line to one MiB and retain one mismatched position. A fresh branch handles each episode. | The Rust test rejected an oversized line. Each command-line trial checked 1,000 synthetic episodes. Median final physical footprint and RSS were 15,712,856 and 48,365,568 bytes, then 15,827,568 and 48,545,792 bytes. |
| Determinism and branch isolation | Compare initial observation, step outputs, rewards and both flags exactly. | A discrepancy at run 401, step 2 was reported and 999 unaffected runs still matched. |
| Security and escape surface | The summary omits guest data. Trusted modules operate under the same import-free restrictions. | Malformed input, duplicate keys, unknown fields, a trap, an incomplete file and an unexpected run count all failed. |
| Cross platform parity | The standalone command uses a standard wheel entry point. | The installed command passed on macOS arm64 under Python 3.11, 3.12 and 3.14. Linux untested. |
| Compiler tier compatibility | Rebuild once and replay using the existing compiled module. | Real Cranelift guests exercised reset, reward and both stop flags. |
| Api and abi stability | The core method is shared by the SDK and its console command. | Successful, mismatched and invalid inputs produced statuses 0, 1 and 2. |
| Hot path latency impact | One operation processes ten episodes. Median time fell from 1.24 ms to 0.88 ms but tail latency increased and mean throughput fell about 19%. | Every trial verified the expected number of independent two-step episodes. Warm p50 / p95 / p99 were 1,237,333 / 5,153,666 / 8,869,500 ns, then 880,083 / 7,549,667 / 24,865,791 ns. Throughput was 543.26 and 438.92 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 27 tests passed against the installed CPython 3.12 wheel.
- 27 Python tests passed on the minimum version, CPython 3.11.
- 27 Python tests passed against the same wheel on CPython 3.14.
- The Python guide ran against the installed package.
- All 19 Rust integration tests passed.
- The Rust guide passed as executable documentation.
- Both crates checked successfully.
- Both crates passed lint with warnings denied.
- Strict Rust documentation build passed.
- 10,000 synthetic episodes across ten fresh processes matched the expected counts.

No customer recording was available. This measures the offline tool using generated records for the scalar Wasm protocol. Exact output checks cannot establish equality of hidden state. Throughput was lower than manual replay in this run.
