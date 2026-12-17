# INF-04 · Move a complete offline WASIX image between hosts

Build and verify a deterministic USTAR from explicit bundle names. Include runtime dependencies and pinned command tools. Install to a fresh directory only after matching the entire trusted inventory.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | Read payloads in chunks of at most one MiB and bound header and trailer sizes. Writes take place inside a new private directory. Test small chunks and truncated transfers. Final memory is a sampled reading, not a peak. Final physical footprint and RSS were 201,286,292 and 212,205,568 bytes, then 21,111,264 and 32,169,984 bytes. |
| Determinism and branch isolation | Isolation | Use two fresh restored cache roots, exclude unrelated files and compare repeated exports after reversing the bundle order. Check the interpreter and command shell independently. |
| Security and escape surface | Security | Do not extract archive-provided paths. Require canonical regular-file headers chosen from trusted local pins, verify all hashes, sizes and padding, and reject extra data. No registry credentials or network access in the transfer. |
| Cross platform parity | Platform | Standard Python handles packaging and validation. The SDK executes native WASIX guests on macOS ARM64. Windows hard-link and directory semantics are untested. |
| Compiler tier compatibility | Compiler | No compiler changes. The archive contains original checked WebCs and wheels. The target supplies its own compatible Python SDK. |
| Api and abi stability | Compatibility | Original preparation and loading paths remain. Delay the SDK import until a guest is required. Identity checks for the existing single-file loaders and the new stream use the same digest function. |
| Hot path latency impact | Latency | Measure full materialization before a second independent digest pass. Compare verified copies from the original directories against streaming from a packed archive. Local filesystem caching affects warm times. Warm p50 / p95 / p99 were 151,763,750 / 161,256,250 / 161,256,250 ns, then 143,541,333 / 166,147,917 / 166,147,917 ns. Throughput was 6.48 and 6.61 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Packaging, altered inputs, cleanup, isolated guest boot and the affected image regression checks passed.
- Byte identity, system reader and all offline installed files verified.
- Ruff passed.
- Formatting passed.
- The two exports were byte-identical, the system tar reader listed every expected member, and a clean offline installation matched all 70 hashes. Restored math, analytics and command guests executed real operations.

The tar is a reproducible transfer of checked assets. Local trusted pins and the correct target SDK are required. Native package redistribution terms depend on the included software.
