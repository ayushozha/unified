# LNG-20a · Private HTTPS and secure WebSockets on WASIX

Enable loopback explicitly for guest Python. Use a one-day test certificate and verify five Python clients against a real private TLS server.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Socket and certificate lifetime | Clients, server and temporary certificate directory close at the end of each run. Retaining SSL objects to count the connections during the timing can increase memory. Host samples include cached modules. No compression or peak measurement. Final physical footprint and RSS were 495,273,136 and 265,273,344 bytes, then 498,451,632 and 276,971,520 bytes. |
| Determinism and branch isolation | Private network | Each client returned the exact empty body and all 16,640 binary bytes after failures. The port is chosen inside each sandbox. Certificates and port numbers vary between runs. |
| Security and escape surface | Explicit network access | Socket access remains disabled unless loopback is explicitly requested. Each client rejected the untrusted peer. An independent handshake also rejected the wrong name. Disposable test identities carry no real credentials. |
| Cross platform parity | Portability | Tested on macOS arm64 with the local OpenSSL command and pinned WASIX packages. Linux execution is pending. |
| Compiler tier compatibility | Compiler coverage | The guest loaded OpenSSL, native aiohttp and the remaining clients under CPython 3.13. No multi-compiler comparison. |
| Api and abi stability | API | The image runner adds an optional boolean. The sandbox command manifest already supported private loopback. No change to the host network default or ABI. |
| Hot path latency impact | TLS latency | Compare reconnecting against reuse on the same private network. A warm step covers one 260-byte POST response inside HTTPX. Warm p50 / p95 / p99 were 42,937,042 / 174,972,500 / 234,288,417 ns, then 5,517,667 / 12,993,292 / 16,267,625 ns. Throughput was 17.72 and 147.67 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 3 integration tests passed with the installed local SDK.
- Ruff passed on the changed Python files.
- Formatting passed on the changed Python files.
- Both modes returned all 33 distinct bodies. Holding the TLS objects verified 33 connections versus one.
- The documented example passed.
- All 27 pinned wheels and the runtime matched.

The benchmark covers authenticated HTTPX on guest loopback. Egress to a local host server requires a separate test. No external services or production keys were used.
