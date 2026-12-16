# LNG-09 · FastAPI and Starlette inside a WASIX interpreter

Load FastAPI and Starlette on top of the existing compiled Pydantic image. Send requests with HTTPX through ASGI without opening a listener.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Image and client lifetime | Bundles load one interpreter and reject duplicate package names. Each client closes on exit. The samples measure host memory after requests, including caches. Peak usage and compression are unmeasured. Final physical footprint and RSS were 530,678,960 and 757,727,232 bytes, then 531,104,968 and 758,136,832 bytes. |
| Determinism and branch isolation | Isolation | Separate scopes handle every request. A fresh valid body succeeded after schema and routing errors on both frameworks. |
| Security and escape surface | Boundaries | The example hands a trusted app directly to HTTPX and disables proxy inheritance. Malformed requests return a generic validation message. The code exposes no public socket or user-supplied URL. |
| Cross platform parity | Portability | Tested the CPython 3.13 WASIX package on macOS arm64. Linux hosts were not tested here. |
| Compiler tier compatibility | Runtime | The installed SDK ran Pydantic 2.13.4 with its native 2.46.4 core. This exercise did not compare compiler tiers. |
| Api and abi stability | API | Adds a separate web image and supports chained manifests. Existing single-layer images still resolve the same filenames. No changes to host ABI. |
| Hot path latency impact | Latency | Both routers process 64 warm requests after the first call. Timings include request construction and response parsing inside the guest. FastAPI took 23% longer at the median than the Starlette route with explicit validation. Warm p50 / p95 / p99 were 551,417 / 1,448,042 / 3,352,458 ns, then 675,500 / 1,920,583 / 3,720,709 ns. Throughput was 1373.81 and 1106.85 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 5 integration tests passed with the installed local SDK.
- Ruff passed on the changed Python files.
- Formatting passed on the changed Python files.
- All 130 ASGI results matched independent status and arithmetic checks. Both sets had the same digest.
- The documented example passed.
- Verified the interpreter and 15 wheels spanning three manifests.

The comparison is limited to small JSON requests. It excludes host-to-guest transport, network I/O, lifespan hooks and WebSockets. The shared-memory transport goal remains separate.
