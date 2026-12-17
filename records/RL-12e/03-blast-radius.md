# RL-12e · Repair live checkout, pricing and risk services

ChronoLab loads three service files from a guest overlay. Validated replacements change the next sale or risk decision. Public pytest examples run in a fresh guest directory. The numeric-only environment still uses its original operations.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | The caller provides three bounded Python functions. The guest holds one installed revision per file and uses temporary paths for replacement and testing. Tests reclaim the dropped branch. Real package imports and fitting can cause system compression. Final physical footprint and RSS were 493,782,072 and 569,933,824 bytes, then 494,830,648 and 570,982,400 bytes. |
| Determinism and branch isolation | Isolation | Nine incidents changed a child without changing the parent. Rewind restored the earlier files, function objects, decisions, open orders and model. The next two steps matched the original branch. |
| Security and escape surface | Security | Only three paths and signatures are accepted. Patch size, arithmetic, expression depth by node count, result range and risk output shape are checked. Execution takes place in the guest. The source generator and expected answers are absent from its mounts. Public examples never decide a private grade. |
| Cross platform parity | Platform | Native macOS arm64 executed the WASIX guest. The guest has no /dev/null in this setup, so the test logger can use the suite's temporary directory. Linux x86_64 and arm64 were not measured. |
| Compiler tier compatibility | Compiler | The existing native runtime and unmodified guest compiled all three approved service bodies. This check does not cover alternative Wasm compiler backends. |
| Api and abi stability | Compatibility | The existing image entry point still reads one test module on stdin. Test reports retain their JSON fields. The default workspace and numerical actions are unchanged. |
| Hot path latency impact | Latency | The comparison includes live business and model steps after patch installation. It excludes installation, pytest, the initial fit and policy inference. Only 23 warm samples per path. Neither p99 nor smaller fractions should be treated as stable. Warm p50 / p95 / p99 were 21,366,333 / 23,876,500 / 24,416,708 ns, then 20,650,291 / 22,752,333 / 22,836,000 ns. Throughput was 46.46 and 48.18 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 120 host tests passed.
- 13 image tests passed, including the real Python testing and numerical stacks.
- Nine native incidents passed. Each case checks the failed public example, the repaired child, parent isolation and replay.
- Eight unit tests and the fleet integration test passed.
- No new diagnostics on changed lines.
- Rustfmt passed.
- Ruff passed.
- Formatting passed.
- The two active runs and final state checks matched.

Service changes are single-return functions with bounded operations. The test harness supplies scripted repairs. This is public behavior only. Training and private scoring are separate.
