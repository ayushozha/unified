# LNG-20 · HTTPS across the sandbox boundary

Test HTTPX and aiohttp with the Wasmer CLI against a loopback-only host server. Permit its exact TCP port and verify a different listening port is refused.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Process lifetime | A temporary CLI directory holds verified archives. Each run closes both host listeners and joins the server thread. The live sample is from the CLI process at first request, before the response. Peak memory and compression are unmeasured. Final physical footprint and RSS were 338,494,544 and 616,366,080 bytes, then 337,183,800 and 605,749,248 bytes. |
| Determinism and branch isolation | Isolation | Two fresh processes and private registries. Each response, the original bytes and the host record agreed, including empty and multi-record binary payloads. Port numbers and certificates vary. |
| Security and escape surface | Network policy | The host receives only a controlled test payload. SDK policy checks the destination after gateway translation. Permit a single TCP port on 127.0.0.1. The private test key stays on the host and a second listening port receives no connections. |
| Cross platform parity | Portability | Verified on macOS arm64 with local host loopback only. No claim for public endpoints, Linux or container-specific networking. |
| Compiler tier compatibility | CLI builds | Used the local release CLI 8.0.0-alpha.1 and the pinned CPython 3.13 WebC. This does not compare compiler tiers. |
| Api and abi stability | Interface | Reuse the existing CLI policy flags and verified guest installer. The Python SDK retains its default of disabled networking. The three client tests and three database tests passed again. |
| Hot path latency impact | Latency | Measure the full request and response in the guest after a first HTTPS call, 32 warm calls per client. The server and client share one host. Warm p50 / p95 / p99 were 1,701,458 / 7,409,416 / 7,877,334 ns, then 693,000 / 3,231,541 / 3,378,083 ns. Throughput was 464.43 and 1098.58 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 2 integration tests passed with the installed local SDK.
- Ruff passed on the changed Python files.
- Formatting passed on the changed Python files.
- All 66 payloads matched at both ends. Both processes received a permission error for the excluded port and no connection reached that listener.
- The documented example passed.
- Private TLS and SQLite regression checks passed.

This verifies outbound TLS to a controlled local host fixture. It does not use external DNS or third-party accounts. Cold timings include varying setup and host load.
