# RL-28b · LiveCodeBench Execution v2 in a private Python guest

Read the checked Execution v2 Parquet split on the host, export only sample IDs, code and inputs, and grade literal output predictions inside a WASIX Python guest.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | Bound input and batch sizes before grading. Scope the guest to a single host context and take separate start and live samples. The readings include client and guest workload. Final physical footprint and RSS were 451,642,952 and 661,094,400 bytes, then 497,714,568 and 739,262,464 bytes. |
| Determinism and branch isolation | Isolation | Require a complete set of unique sample IDs. Parse only permitted output literals in the guest without executing the question code or submitted expression. |
| Security and escape surface | Security | Use a bounded AST and literal evaluation only. Neither problem code nor model code is executed. Oversized, recursive, callable or unsupported expressions do not earn credit. Check source sizes and hashes before use. Keep downloaded inputs and references outside the repository. |
| Cross platform parity | Platform | Run local macOS ARM64 with the installed Python SDK and WASIX CPython. Network preparation and scoring are separate. No hosted leaderboard submission. |
| Compiler tier compatibility | Compiler | Use the existing python313 image and guest interpreter. No compiler changes or native execution of model output. |
| Api and abi stability | Compatibility | Provide a standalone JSON interface. Keep revision and split definitions explicit. Use strict identifiers and reject missing, extra or duplicate predictions. |
| Hot path latency impact | Latency | Compare batches of 100 and 479 on the same reference workload. One warm operation below grades an entire selected split. Ten warm passes per process. Generation is excluded. Warm p50 / p95 / p99 were 517,654,792 / 571,643,541 / 571,643,541 ns, then 118,242,792 / 124,327,917 / 124,327,917 ns. Throughput was 1.88 and 8.63 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 38 tests passed. Execution v2 and MATH-500 checks passed together. Coverage includes repeated questions, malformed submissions and private result handling.
- Ruff passed.
- Formatting passed.
- Each of two processes matched every reference and blank verdict across 11 passes over all 479 samples.

The adapter covers the Execution v2 output prediction split. It excludes code generation, self-repair and other LiveCodeBench tasks. The workload alternates reference and blank predictions.
