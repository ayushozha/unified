# RL-28c · BFCL v4 Python and relevance in a private Python guest

Prepare eleven Python and relevance categories, export opaque IDs and score decoded calls privately with the pinned Python checker.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | Bound input and batch sizes before grading. Scope the guest to a single host context and take separate start and live samples. The readings include client and guest workload. Final physical footprint and RSS were 395,166,872 and 681,115,648 bytes, then 436,077,888 and 608,108,544 bytes. |
| Determinism and branch isolation | Isolation | Derive per-revision IDs, sort them independently of category and omit targets and category labels from the exported prompts. Reject malformed calls separately from abstentions. |
| Security and escape surface | Security | Pinned checker functions compare Python argument trees or relevance. The import prelude supplies only the Python native-name configuration. No proposed function is invoked. Prompts and identifiers are sorted independently of the source labels. Check source sizes and hashes before use. Keep downloaded inputs and references outside the repository. |
| Cross platform parity | Platform | Run local macOS ARM64 with the installed Python SDK and WASIX CPython. Network preparation and scoring are separate. No hosted leaderboard submission. |
| Compiler tier compatibility | Compiler | Use the existing python313 image and guest interpreter. No compiler changes or native execution of model output. |
| Api and abi stability | Compatibility | Provide a standalone JSON interface. Keep revision and split definitions explicit. Use strict identifiers and reject missing, extra or duplicate predictions. |
| Hot path latency impact | Latency | Compare batches of 64 and 128 on the same reference workload. One warm operation below grades an entire selected split. Ten warm passes per process. Generation is excluded. Warm p50 / p95 / p99 were 1,680,802,917 / 1,771,194,000 / 1,771,194,000 ns, then 857,448,125 / 878,564,083 / 878,564,083 ns. Throughput was 0.59 and 1.17 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 11 tests passed. The BFCL checks exercised all selected categories, reference Python calls, empty calls, invalid argument shapes, missing scores and extra outputs.
- Ruff passed.
- Formatting passed.
- Two batch sizes matched every expected verdict across 11 passes over 1,000 non-live Python cases per process. The full split test also checked abstentions across 3,491 examples.

Selected BFCL v4 categories cover 3,491 cases. The throughput check only uses 1,000 non-live Python calls with reference and empty predictions. Java, JavaScript, multi-turn and agent tasks are outside this adapter. No overall BFCL score is computed.
