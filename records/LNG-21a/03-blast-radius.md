# LNG-21a · Bind FastAPI and Flask applications to byte handlers

Add a Flask layer to the web image and adapters for one synchronous ASGI or WSGI POST path. Return an HTTP status and bytes. Parse no guest source from requests.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Transfer size | Bound requests and framed results to 32 KiB each. Server and app allocations remain subject to the world limits. Host samples include shared caches. Compression and peak usage are unmeasured. Final physical footprint and RSS were 585,467,104 and 640,860,160 bytes, then 585,975,008 and 641,531,904 bytes. |
| Determinism and branch isolation | Request state | Each call builds a new request and isolates context variable assignments. App globals persist by design. The example uses stateless routes. |
| Security and escape surface | Sandbox | Use literal paths, private request streams and verified wheels. The guest needs no network grant. The handler may change state before failing, so do not retry side effects automatically. |
| Cross platform parity | Platforms | Measured on macOS arm64 with WASIX wasm32 CPython. Linux hosts are untested. |
| Compiler tier compatibility | Compiler | Reused the installed release Wasmer Python SDK. No compiler changes. |
| Api and abi stability | API | Support synchronous POST, including multiple response chunks. Status and body are returned. No streaming, query parsing, header forwarding, lifespan execution or asynchronous waiting. |
| Hot path latency impact | Timing | Each sample covers a pair of requests to actual routes. Median in-guest latency improved. The 99th percentile worsened and represents one slow sample among 64 warm pairs. Warm p50 / p95 / p99 were 1,119,458 / 2,238,000 / 3,272,125 ns, then 178,208 / 464,042 / 4,159,375 ns. Throughput was 779.07 and 3497.03 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 20 integration tests passed with the installed local SDK.
- Ruff passed on the changed Python files.
- Formatting passed on the changed Python files.
- Each mode returned 130 correct status and binary body pairs. Both sets matched the independent expected digest.
- The documented example passed.

These are in-guest pairs. The host crossing and the single-turn latency goal are unverified. App state is shared between requests to the same interpreter.
