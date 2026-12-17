# PAR-06 · Balance variable-length episodes without moving a running guest

Use local FIFO queues of seed indices and let idle peers take unstarted work. Retain one interpreter per executing thread. Place every result at its original index before reduction.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | Allocate a finite set of seed indices and one result per episode. Never enqueue a guest, memory pointer or Store. Sample physical and resident bytes at eight fixed completions. |
| Determinism and branch isolation | Isolation | Run each episode on a single owner. Compare serial and parallel outcomes, verify exact seed counts and order, keep prior summation grouping and propagate worker failure instead of scoring partial output. |
| Security and escape surface | Security | Queues carry only internal array indices from the current batch. No new file, network or guest operation. The scheduler cannot accept more work after dispatch. |
| Cross platform parity | Platform | The benchmark uses eight local Apple Silicon workers. Crossbeam supplies the existing portable thread queues. No architecture-specific scheduler API was added. |
| Compiler tier compatibility | Compiler | Use the existing World interpreter and compiler. No changes to code generation or the Wasm module. |
| Api and abi stability | Compatibility | Retain public command-line behavior and result schema. Preserve the previous reduction width even when workers finish in a different order. |
| Hot path latency impact | Latency | Measure waiting from common release, service and complete response time for regular and mixed horizons. Include interpreter construction in queue delay and worker join in total throughput. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Built the optimized worker.
- The enabled optimized Rust tests passed. Ignored workload tests are separate.
- No new Clippy findings on added lines. Existing warnings remain.
- The Python integration checks passed with the rebuilt release worker.
- Ruff passed.
- Formatting passed.
- Eight release processes checked 1,024 ordered outcomes against fixed assignment for regular and uneven horizons. At least one unstarted job changed workers under the uneven mix.
- The new scheduling module passed rustfmt.
- The live serial and parallel Python policies agreed on the test seeds.
- The timed binary was freshly built from this worktree before the run.

The workload distributes independent episodes. It cannot interrupt one slow in-flight episode or promise an upper latency bound for an arbitrary policy.
