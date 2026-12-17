# RL-28a · MATH-500 in a private Python guest

Prepare the pinned OpenAI PRM800K split and grader, export only the problems and score complete final-answer files inside a private WASIX Python guest.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | Bound input and batch sizes before grading. Scope the guest to a single host context and take separate start and live samples. The readings include client and guest workload. Final physical footprint and RSS were 416,515,248 and 378,142,720 bytes, then 332,973,112 and 578,945,024 bytes. |
| Determinism and branch isolation | Isolation | Return an unscored verdict and withhold aggregate accuracy until every comparison is resolved. |
| Security and escape surface | Security | Use the pinned upstream normalizer and grader. Only bounded arithmetic can reach the symbolic parser in the guest. An unresolved expression blocks aggregate accuracy and returns exit status 2. Check source sizes and hashes before use. Keep downloaded inputs and references outside the repository. |
| Cross platform parity | Platform | Run local macOS ARM64 with the installed Python SDK and WASIX CPython. Network preparation and scoring are separate. No hosted leaderboard submission. |
| Compiler tier compatibility | Compiler | Use the existing math image and guest interpreter. No compiler changes or native execution of model output. |
| Api and abi stability | Compatibility | Provide a standalone JSON interface. Keep revision and split definitions explicit. Use strict identifiers and reject missing, extra or duplicate predictions. |
| Hot path latency impact | Latency | Compare batches of 100 and 500 on the same reference workload. One warm operation below grades an entire selected split. Ten warm passes per process. Generation is excluded. Warm p50 / p95 / p99 were 1,178,135,708 / 1,253,024,875 / 1,253,024,875 ns, then 237,915,834 / 262,804,084 / 262,804,084 ns. Throughput was 0.84 and 4.16 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 19 tests passed. MATH-500 cases include every reference and blank answer plus mixed forms, unsupported inputs, missing IDs and duplicate fields.
- Ruff passed.
- Formatting passed.
- Two fresh processes matched every expected verdict in 11 passes over 500 reference and blank inputs each.

The measurement uses exact reference answers or blanks. It includes normalization and excludes the cost of a symbolic fallback. The bounded parser can decline expressions accepted by an unconstrained grader.
