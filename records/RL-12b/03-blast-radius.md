# RL-12b · Settle orders in the model transaction

The ChronoLab guest posts balanced integer sales and costs, runs the inventory and incident triggers and keeps the model registry on the same SQLite connection. Committing on one branch and rolling back on the other preserves both futures.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | All six tables live on one guest-owned SQLite connection. The script creates a schema before starting the streaming transaction. The two paths sample whole-process memory after the same number of continuations. Final physical footprint and RSS were 486,720,568 and 223,019,008 bytes, then 439,026,744 and 315,867,136 bytes. |
| Determinism and branch isolation | Isolation | A committed sale on one branch did not appear on its parent. Replaying both actions in opposite branches reproduced the original fingerprints. SQL rollback alone retained a changed model. |
| Security and escape surface | Security | Only fixed internal layouts supply column names. Order values are bound parameters. The paired journal has no separate half-entry API. This public simulation is not the private grading authority. |
| Cross platform parity | Platform | Tested the guest image and native release runtime on macOS arm64. Host pandas 3.0.6 was used only for an additional local check. The pinned WASIX build is 3.0.4. No datetime behavior is covered. |
| Compiler tier compatibility | Compiler | No change to engine code, package archives or compiler defaults. The real CPython guest loaded the same 179 extension modules. |
| Api and abi stability | Compatibility | Existing open_stream(seed) still supplies its own database. The optional caller connection must have no open transaction. Native SDK and Wasm ABIs are unchanged. |
| Hot path latency impact | Latency | Both workloads start with a loaded interpreter. Each measured update processes 500 new arrivals. Seven of 13 calls settle all orders. Only 12 warm results were captured per setting. Treat these as workload observations. Warm p50 / p95 / p99 were 109,610,250 / 139,122,791 / 139,122,791 ns, then 43,867,125 / 63,898,542 / 63,898,542 ns. Throughput was 8.95 and 21.53 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 45 passed across physical schemas, insufficient stock, duplicate or invalid postings, late settlement, overpayment and transaction rollback.
- Three host fixtures restored the expected SQL state.
- 10 passed. The real WASIX guest handled all three layouts and verified SQLite integrity.
- Both native tests passed after committing one branch and rolling back another.
- Seven unit tests and one fleet integration test passed.
- No new warnings in the changed lines.
- Rust formatting passed.
- Ruff passed.
- Ruff formatting passed.
- All 13 verified continuation digests matched in order.

This is one component of the ChronoLab training environment. The private verifier, service patches, held-out cases and optimizer updates are separate work. The simulated book is not an accounting service.
