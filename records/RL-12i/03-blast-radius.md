# RL-12i · Generate complete incident commands with a CPU LoRA policy

Reuse the verified Qwen2.5 base, sample public commands from a bounded grammar and keep each nontrivial token probability for training.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | Per-instance grammar and prompt caches have fixed capacity. The CPU projection reads just the legal rows. Each run uses a fresh Python process and reports process memory before imports and after decoding. The operating system may reclaim pages. Final physical footprint and RSS were 2,432,535,432 and 2,496,872,448 bytes, then 2,520,550,328 and 2,585,067,520 bytes. |
| Determinism and branch isolation | Isolation | Each request has a caller-supplied random stream. Equal contexts can share a hidden state while legal tokens and samples remain per row. Full-vocabulary checks cover unequal lengths and mixed grammars. |
| Security and escape surface | Security | All model files are local. Check the model weight digest before use and disable remote model code. Only the public grammar generates command text. Trusted callers supply local tokenizer files and prompt text. |
| Cross platform parity | Platform | Tested on macOS arm64 with float32 on CPU. No CUDA, MPS, Linux host or inference server was tested. |
| Compiler tier compatibility | Compiler | No engine or compiler changes. The attention mask is right-padded and the chosen hidden state is the last non-padding entry. |
| Api and abi stability | Compatibility | The existing two-action TRL example uses the same verified model factory. Its update and prior integration tests pass. No package dependency was added to the guest or SDK. |
| Hot path latency impact | Latency | Each sample measures a group of eight tool calls, including tokenizer work and sampling. There are 24 warm groups per process. This excludes worker execution and learning. Warm p50 / p95 / p99 were 804,182,375 / 1,429,959,584 / 1,567,020,000 ns, then 197,706,125 / 577,768,333 / 578,974,750 ns. Throughput was 1.08 and 3.14 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 14 passed with a Transformers deprecation warning.
- One real CPU update with a frozen base and changed adapter.
- 18 tests passed.
- Ruff passed.
- Formatting passed.
- The sampled command and probability comparison passed.

This bounded grammar is narrower than open-ended coding. The learner has not been evaluated for convergence or generalization by this experiment.
