# INT-05 · OpenEnv runtime provider for discrete Wasmer worlds

A standard OpenEnv client now runs against a supplied Wasmer world. Separate WebSocket sessions use private branches and share one loopback listener.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Server lifetime | A single server thread owns the socket. The owner shuts it down and joins the thread. The port reuse test passes. Memory includes both client and server. Final physical footprint and RSS were 176,440,136 and 215,826,432 bytes, then 179,176,264 and 218,791,936 bytes. |
| Determinism and branch isolation | Session isolation | Two clients kept separate seeds, episode identifiers and step counts. A guest trap left the previous world and its metadata intact. |
| Security and escape surface | Local transport | Only the random loopback path admits connections. Browser origins, environment overrides, extra workers and project paths are rejected. The host must choose bounded guests and keep the endpoint private. |
| Cross platform parity | Platforms | Tested on macOS arm64. Linux x86_64 and arm64 were not measured. |
| Compiler tier compatibility | Compiler tiers | The staged Python layer used the optimized AGT-25a extension. No compiler paths changed. |
| Api and abi stability | Public API | Optional openenv extra for OpenEnv 0.3.0 with the non-container runtime interface. No C or WASIX change. |
| Hot path latency impact | Warm steps | The protocol adds a median 204.959 microseconds per step over a direct call. The two paths use the same world and operator inputs. Warm p50 / p95 / p99 were 7,916 / 10,667 / 18,166 ns, then 212,875 / 354,958 / 722,291 ns. Throughput was 118629.01 and 4042.7 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 15 tests passed with the changed Python package and optimized native module.
- owner and sibling have separate step counts.
- Ruff passed on the changed Python files.
- Formatting passed on the changed Python files.
- All 1,799 observation, reward and done tuples matched on each path. The seven remote sessions each reported 257 steps.

A local discrete Wasmer world is supplied explicitly. The provider supports the OpenEnv WebSocket client. It does not import external Spaces or supply a general Docker runtime.
