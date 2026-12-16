# INT-12 · FastMCP CodeMode in offline WASIX Python

Accept FastMCP's existing CodeMode sandbox provider protocol. Run guest statements, return expressions and awaited calls in a fresh Monty-style checkout. Execute approved tools on the host and cancel pending async work on disconnect.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Each request creates one checkout. Keep host work bounded by a deadline and close the session on cancellation. | Confirmed cleanup after an interrupted asynchronous callback and a blocked guest. Memory peaks were not measured. Final physical footprint and RSS were 83,198,576 and 101,957,632 bytes, then 788,629,088 and 1,058,865,152 bytes. |
| Determinism and branch isolation | Every request gets new guest state. Tool authority stays with its request. | Verified a fresh workspace and rejection of a handler from an earlier request. |
| Security and escape surface | Host tools receive untrusted arguments. The client must not obtain a hidden tool by naming it. | The real FastMCP catalog blocked an unauthorized tool, missing arguments and a third call beyond the configured two. The guest did not see a host environment marker or host exception details. |
| Cross platform parity | This provider uses Python and the existing guest interpreter. | macOS arm64 verified locally. Linux remains unmeasured. |
| Compiler tier compatibility | No runtime compiler changes. | Staged the provider sources with the unchanged optimized INT-12a extension. No other compiler tier was tested. |
| Api and abi stability | Use FastMCP 3.4.16's SandboxProvider protocol. | The client worked with the built-in 0.0.17 provider and with the new implementation. It returned 81 for a request that called square twice starting at 3. |
| Hot path latency impact | New guest startup is costly. The median full request took 1.86 s in the new provider and 1.37 ms in the built-in provider. | Both series include request dispatch and two tool calls. Only five warm samples per path. These timings do not establish production capacity. Warm p50 / p95 / p99 were 1,365,916 / 1,501,750 / 1,501,750 ns, then 1,855,221,958 / 2,022,858,500 / 2,022,858,500 ns. Throughput was 761.08 and 0.53 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 8 tests passed with the changed Python package and optimized native module.
- FastMCP execute returned 81.
- Ruff passed on the changed Python files.
- Formatting passed on the changed Python files.
- Six requests per provider yielded identical text and exactly twelve authorized tool calls per provider. Full-client cancellation and authorization behavior were tested separately.
- One additional full-client test stopped an active tool by its real MCP request ID and pinged the surviving connection.

This is a functional integration for JSON data. Use external resource limits for untrusted tenants. Synchronous tools still need explicit timeouts. The Wasmer path was substantially slower than FastMCP's built-in provider.
