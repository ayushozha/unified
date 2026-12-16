# CI-04 · Guard OmniWorld guest access and validate buffer descriptors

Replace raw shared-to-mutable slice conversion with the engine's scoped memory guards. Validate and copy descriptors before I/O. Keep memory locks outside virtual file operations and transitions into guest code.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Lifetime and memory | The compiler enforces the closure scope of each guard. Access no longer borrows the entire linear memory beyond the state lock. The new sample ended about 8.2 MB higher. Peak usage, allocation provenance and compression are unmeasured. Final physical footprint and RSS were 113,099,352 and 134,332,416 bytes, then 121,274,968 and 142,606,336 bytes. |
| Determinism and branch isolation | State isolation | The turn trace, a sibling, a rewind, both HTTP applications and a fresh executor mounting a saved slot all passed. Scalar writes retain little-endian encoding. |
| Security and escape surface | Input ranges | Reject invalid scalar locations, truncated buffer descriptions and invalid Python statements. Copy all vector ranges before a write so one region cannot change the next descriptor. The guest still needs independent resource limits. This is not a general audit of the virtual kernel. |
| Cross platform parity | Host | Release tests ran on macOS arm64 with wasm32 CPython. Other hosts are untested. |
| Compiler tier compatibility | Engine | Clippy completes without the original error. The original 28 warnings per target remain. No lint is suppressed. |
| Api and abi stability | Interface | GuestCtx is internal to the benchmark. Invalid memory accesses return the existing WASI invalid-argument result on the updated paths. Invalid Python source buffers fail before execution. |
| Hot path latency impact | Timing | The same eight-episode trace had a higher median and lower 95th and 99th percentiles. Separate test sessions and concurrent host activity limit causal claims. The new memory guard adds short locks. Warm p50 / p95 / p99 were 10,125 / 238,708 / 429,042 ns, then 11,708 / 220,250 / 344,833 ns. Throughput was 14148.43 and 12853.61 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Nine non-timing tests passed with the Python package and bridge wheels. Three timing cases were excluded.
- The fleet checkpoint test passed.
- The failing borrow diagnostic cleared. The original 28 warnings per target remain.
- Formatting checked on the new memory module and HTTP reference.
- Python lint passed.
- Matched the original PAR-05 digest exactly.

The benchmark compares runs made at different times. Nightly Clippy retains 28 existing warnings per target. The tests do not establish operating-system sandbox guarantees or cross-platform parity.
