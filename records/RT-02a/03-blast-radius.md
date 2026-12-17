# RT-02a · Count the time a live turn waits for a worker

Pace arrivals independently of completions across fixed world owners. Drain the complete stream and report service, wait and time to a retained snapshot for each request. Preserve immediate round measurements.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | Precompute request offsets and reserve samples before the first request. Observe standby and active footprints with all workers parked and all 4,096 slots live. Release all slots and record post-check memory. |
| Determinism and branch isolation | Isolation | Keep each slot on one thread. Check all three active transitions against serial references and verify every restored transaction and ordered fingerprint after the last request. |
| Security and escape surface | Security | The optional input is a positive integer rate scoped to a local test process. Bound work by the existing test world counts. No public endpoint or new guest capability. |
| Cross platform parity | Platform | Use Rust monotonic time on ARM macOS. A sleeping worker can start late. Include that delay in each measured response. No kernel or affinity changes. |
| Compiler tier compatibility | Compiler | The changed Rust code lives in a test module. The active guest and optimizer settings are unchanged. |
| Api and abi stability | Compatibility | The unpaced test retains its original timing windows. Explicitly clear the ambient rate in ordinary Python calls. The scheduled run uses one continuous window and separate response fields. |
| Hot path latency impact | Latency | Count threshold misses from unrounded values. Construct pooled histograms outside the timed loop. Queue wait plus service equals complete latency for every request. Keep actual throughput after drain and individual per-process results. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Built the optimized worker.
- The enabled optimized Rust tests passed. Ignored workload tests are separate.
- No new Clippy findings on added lines. Existing warnings remain.
- The checked Rust modules passed formatting.
- Ruff passed.
- Formatting passed.
- All 18 processes verified 221,184 turns and 73,728 final live states at six offered rates. The arrival test and the ordinary path agreed on a separate 256-world comparison.
- Six Python checks passed for input validation, environment isolation, missing times and cross-run digests.
- Both configurations produced all 768 expected outputs and the same 256 final fingerprints.

The finite stream includes timer wake-up and any unavailability of its assigned worker. It excludes network time, model inference and setup. No 24-hour or production guarantee.
