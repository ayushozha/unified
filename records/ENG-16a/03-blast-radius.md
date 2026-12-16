# ENG-16a · Release fitted Python branches on worker reuse

The loaded extension owns its late binding. The store callback takes a temporary reference while dispatching and returns a runtime error when the binding is missing. Loading, forking and remounting use the same rule.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | The control holds the old roots through the last import. In five natural drop cycles, 48,832 objects were reclaimed each time. All nine live object counts, table charges and the post-first-cycle slot capacity stayed constant. Freed slots can remain allocated for reuse. Final physical footprint and RSS were 534,545,536 and 407,994,368 bytes, then 506,725,432 and 391,348,224 bytes. |
| Determinism and branch isolation | Isolation | The child advanced the model and SQL state. The parent preserved the initial digest through five forks and then produced the same next state. Releasing the final world left no instances, memories, tables or table elements. |
| Security and escape surface | Security | A store-owned weak handle cannot keep a dropped module alive. A call with an unloaded or unbound target returns a controlled runtime error. The existing VM reachability checks and quota accounting still run. |
| Cross platform parity | Platform | Exercised the native macOS arm64 runtime. Linux x86_64 and arm64 received no platform changes and were not measured for this test. |
| Compiler tier compatibility | Compiler | No change to guest bytecode, engine compilation, symbol resolution order or compiler configuration. Only host-side extension binding ownership changed. |
| Api and abi stability | Compatibility | The existing world handle layout, public guest signatures and ABI remain unchanged. Code retaining an actual owner can still use the callback until the owner is released. |
| Hot path latency impact | Latency | The unit is a single integer global allocation, read and drop after retiring a loaded child. The control holds extra roots deliberately. Five complete child releases took 24.87 to 29.11 ms. The comparison does not predict guest step latency. Warm p50 / p95 / p99 were 8,986,958 / 13,830,500 / 19,967,958 ns, then 125 / 125 / 209 ns. Throughput was 104.73 and 7968127.49 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Three tests passed including missing metadata and the unbound, live and unloaded callback states.
- Five mutated children released all their live counts and never changed the parent.
- Eight unit tests and one fleet integration test passed.
- No new diagnostics in the modified lines.
- Rustfmt passed on both modules.
- Ruff passed.
- Formatting passed.
- All import values and final parent state matched.

The microbenchmark isolates allocation after release. It excludes initial reclamation and uses the current binary for both processes. The control reproduces the former ownership pattern. A five-cycle check cannot establish a long-running memory bound.
