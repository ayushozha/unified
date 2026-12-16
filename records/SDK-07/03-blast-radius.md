# SDK-07 · Parallel batches with ordered publication

A fixed pool of Wasmer worlds now runs in parallel without holding the Python interpreter lock. A failed batch preserves all lanes, including their counters and stop state.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | One private warm store per worker. Each completed batch releases obsolete snapshots. Worker count is bounded by host parallelism and number of lanes. | Repeated execution of 16 independent lanes verified each result. More worker stores cost memory. Median final physical footprint and RSS were 17,138,264 and 49,463,296 bytes, then 17,400,456 and 49,692,672 bytes. |
| Determinism and branch isolation | Indexed collection selects failures by input order and publishes all changes together. | Mixed failures, seed 99, terminal episodes, selective reset and repeat calls passed. |
| Security and escape surface | No Python objects enter the worker functions. Staging is bounded by batch length but memory use still depends on the program. | Huge sizes, invalid worker counts, integer overflow, reentry and fuel exhaustion were checked. |
| Cross platform parity | The public batch API is platform independent. | Tested macOS arm64 and Python 3.11, 3.12 and 3.14. Linux hosts untested. |
| Compiler tier compatibility | Use existing metered Cranelift executors. | Both sequential and parallel tests exercised real multi-result Wasm. |
| Api and abi stability | The existing scalar SDK is unchanged. Reset accepts optional per-lane seeds. | An independent Python thread observed the exclusive pool borrow while guest code ran. All three interpreter builds passed. |
| Hot path latency impact | One operation runs sixteen transitions. Parallel throughput improved about 6% in this run. The 99th percentile rose from 6.50 ms to 8.19 ms, so these results do not guarantee faster tails. | Ten independent processes verified all 82,080 transitions. Warm p50 / p95 / p99 were 560,666 / 2,886,584 / 6,502,958 ns, then 404,833 / 3,225,750 / 8,192,041 ns. Throughput was 1,039.91 and 1,104.65 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 19 tests passed against the installed CPython 3.12 wheel.
- 19 Python tests passed on the minimum version, CPython 3.11.
- 19 Python tests passed against the same wheel on CPython 3.14.
- The Python guide ran against the installed package.
- All 15 Rust integration tests passed.
- The Rust guide passed as executable documentation.
- Both crates checked successfully.
- Both crates passed lint with warnings denied.
- Strict Rust documentation build passed.
- 5,130 ordered batches of 16 matched an independent digest.

Errors roll back guest state. This protocol accepts scalar actions. Worker stores and simultaneous tentative images increase memory demand. The throughput unit is batches per second. The 99th percentile regressed with four workers.
