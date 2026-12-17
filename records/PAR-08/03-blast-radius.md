# PAR-08 · Admit urgent batches with bounded overtaking

Add two bounded FIFO queues to optional shared admission. Enforce an admission deadline and a cap on urgent overtakes. Execute the admitted batch on its original pool.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | The queues contain ticket IDs bounded by waiting capacity. Block on the caller instead of occupying pool threads. Test oversized requests, capacity, memory failure and permit return. Final physical footprint and RSS were 3,899,896 and 13,582,336 bytes, then 3,965,444 and 13,639,680 bytes. |
| Determinism and branch isolation | Isolation | Preserve order within each queue, prevent bypass by immediate requests, and reserve all lanes atomically. Check trap cleanup and serial output digests across three independent pools. |
| Security and escape surface | Security | Bound admission waiting by a caller-supplied deadline. Reject over-limit and expired requests without guest fuel. Do not bypass memory limits or extend guest deadlines. |
| Cross platform parity | Platform | Exercise the standard Rust mutex and condition variable on ARM macOS and Linux ARM64 and x86-64. No priority privileges are required. |
| Compiler tier compatibility | Compiler | Scheduling is outside execution. The compiler and Wasm ABI are unchanged. |
| Api and abi stability | Compatibility | Existing immediate constructors retain their atomic admission path. Explicit queuing requires a shared priority guard. Ordinary submissions cannot cut ahead of queued work. |
| Hot path latency impact | Latency | Measure the last submitter from request through execution under FIFO and urgent priority. Record both earlier callers and overall throughput as well. The setup deliberately queues all three requests before capacity is released. Warm p50 / p95 / p99 were 728,416 / 924,417 / 1,011,000 ns, then 233,291 / 277,709 / 341,583 ns. Throughput was 1287.84 and 1313.78 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- The enabled release unit, integration and documentation tests passed on macOS.
- The release library compiled.
- Strict Clippy passed.
- The checked Rust modules passed rustfmt.
- The focused tests passed under Linux x86-64 emulation.
- The Linux library tests passed.
- The focused tests passed in an ARM Linux guest.
- Ruff passed.
- Formatting passed.
- Four processes verified every outcome and the full digest across 192,384 lane updates. Each of 2,004 rounds ended with an empty queue and no lane permits outstanding.
- The Linux x86-64 executable was freshly built from this checkout.
- The Linux ARM64 executable was freshly built from this checkout.
- The release test executable was rebuilt from this checkout in a private target directory.

The urgent burst bound addresses queue fairness only. Waiting for a large head request can leave capacity unused. These measurements intentionally create contention and do not model a production traffic distribution.
