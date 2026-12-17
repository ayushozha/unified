# RL-12g · Grade a terminal snapshot in separate Wasm memory

A read-only inspection branch exports public data. A private Store uses independent SQL, holdout ranking and pytest to return a grade to the controller.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | A disposable copy exports the report. The independent interpreter keeps one clean snapshot across grades. The fork baseline also holds a temporary evaluator until reclamation. Reported memory covers both runtimes and possible OS compression. Final physical footprint and RSS were 1,010,075,304 and 1,154,088,960 bytes, then 995,280,528 and 1,139,310,592 bytes. |
| Determinism and branch isolation | Isolation | The inspection branch alone switches SQLite to query-only. Regrading returned identical results. The agent retained its own globals, transaction, model and files. |
| Security and escape surface | Security | Private code is compiled only in the other Store. Candidate functions obey the existing restricted service contract and fixed paths. The envelope uses JSON arrays. The grader opens no agent-supplied database or pickle. This does not establish resistance to every possible attack. |
| Cross platform parity | Platform | The native macOS arm64 process ran both WASIX guests. Linux arm64 and x86_64 were not measured. |
| Compiler tier compatibility | Compiler | The existing compiled guest and extension loading path are shared. The comparison uses two private world lifetimes with identical compiler settings. |
| Api and abi stability | Compatibility | Public tool replies remain unchanged. Missing or unfinished evidence and test infrastructure faults are errors. Model scores are synthetic task feedback. |
| Hot path latency impact | Latency | Both paths include the copy for inspection, JSON transfer and all scoring work. Only 17 warm grades per path. The comparison excludes training and initial capture. Warm p50 / p95 / p99 were 241,931,625 / 272,839,542 / 272,839,542 ns, then 204,119,625 / 230,294,750 / 230,294,750 ns. Throughput was 4 and 4.82 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 41 independent host checks passed.
- Verified grades, query-only inspection, rejection of unfinished cases and isolation.
- Eight unit tests and the fleet integration test passed.
- No new diagnostics on changed lines.
- Rustfmt passed.
- Ruff passed.
- Formatting passed.
- All 36 grades matched within and across the two modes.

A separate interpreter in the same host process isolates these public tools. The source repository contains the deterministic generator. This test does not evaluate learned behavior.
