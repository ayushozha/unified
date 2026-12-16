# INT-12a · Interrupt selected tool-driven Python guests

Add an optional one-way signal to the Python tool exchange and Monty checkout. Wait for the existing process cleanup before returning an interrupted result. Preserve the recording of earlier calls.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | A watch flag and waiting future are local to each operation. | No polling thread or timer loop was added. The signal uses Tokio watch. Process wait collects the result on each exit. Final physical footprint and RSS were 467,977,368 and 680,148,992 bytes, then 492,848,328 and 705,003,520 bytes. |
| Determinism and branch isolation | An interrupted call must preserve previous replies while releasing the guest. | Verified a stop during the first callback, ignored later calls, and successful replay of the earlier response. A separate checkout completed normally. |
| Security and escape surface | Cancellation cannot undo a host action or forcibly interrupt synchronous Python code. | The tests covered cancellation before launch, while waiting, and before the next request. Host work still requires its own deadline. |
| Cross platform parity | The change reuses the existing native process API. | Local macOS arm64 release wheel exercised. Linux remains untested. |
| Compiler tier compatibility | No lowering, code generation or trap-handler changes. | Nightly Rust built the optimized SDK and strict Clippy passed on the binding. |
| Api and abi stability | Both new keyword arguments are optional. A reused signal remains cancelled. | All existing 127 Python SDK tests passed. The new five cases include duplicate cancellation and an independent guest. |
| Hot path latency impact | Compare complete successful commands on one warmed world, then interrupt eight separate waits. | Median interruption to return was 4.07 ms across 8 waits. The slowest took 4.78 ms. Small series. The listener ran after the baseline so the startup costs are not directly comparable. Warm p50 / p95 / p99 were 176,686,083 / 182,040,833 / 182,040,833 ns, then 175,254,000 / 176,689,625 / 176,689,625 ns. Throughput was 5.65 and 5.71 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Five interruption and isolation tests passed.
- All 127 previous SDK tests passed.
- Clippy passed on the binding.
- The optimized wheel built successfully.
- Ruff passed on the changed Python files.
- Formatting passed on the changed Python files.
- All eight interrupted commands returned no final result. Each earlier response could be replayed without a live tool. Eight complete replies and recordings per path matched byte for byte.

An empty pre-cancelled call raises before spawning. A running callback remains responsible for timely return. In an idle Monty session exit the checkout to unblock the worker. The FastMCP client integration is measured separately.
