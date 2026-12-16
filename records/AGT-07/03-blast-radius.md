# AGT-07 · Python, shell, local API and SQL in one guest workspace

An explicit agent image combines the pinned shell packages and Python web runtime. The sample queues jobs with dash, sends requests to FastAPI, and commits a batch of SQLite results together.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Workspace memory | Workspaces hold local files until the commands finish and the context closes. Guest SQL connections and clients close on both success and failure. Host process samples include cached modules. Peak and compression effects are unmeasured. Final physical footprint and RSS were 747,177,304 and 866,680,832 bytes, then 897,631,816 and 782,483,456 bytes. |
| Determinism and branch isolation | Transactions and isolation | SQLite rolled back a valid first request if a later request failed. Earlier transactions survived. The second workspace did not contain the first workspace's marker or database. A signed integer overflow also rolled back earlier writes in the batch. |
| Security and escape surface | Permissions | Only opt-in agent sessions combine the tools. The shell and Python share a trust boundary. Guest code can modify the supplied application. Pass arguments and data separately. The host environment marker was absent and the host call to ungranted Git was denied. |
| Cross platform parity | Portability | Verified macOS arm64 with the pinned WASIX packages. Linux execution was not repeated here. |
| Compiler tier compatibility | Runtime coverage | The installed local SDK runs Python and dash. It did not compare compiler tiers. |
| Api and abi stability | Existing interfaces | Existing shell and Python entry points keep their own policies. All 18 standalone regression checks passed. No changes to Rust, C or WASIX ABI. |
| Hot path latency impact | Batch timings | Each measured group executes four HTTP calls and SQL writes. The per-item path reconstructs the app, client and transaction each time. Grouping changes rollback granularity. Warm p50 / p95 / p99 were 43,959,083 / 73,622,208 / 73,622,208 ns, then 24,986,458 / 57,402,500 / 57,402,500 ns. Throughput was 21.33 and 36.42 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 3 integration tests passed with the installed local SDK.
- Ruff passed on the changed Python files.
- Formatting passed on the changed Python files.
- All 136 persisted labels and totals and all 34 cumulative counts matched independent expectations across both modes.
- The documented example passed.
- All 18 existing tool, shell, validation, and web checks passed.

This private workspace runs only local API requests. External actions, deduplication and persistence across sandbox shutdown are separate features. Grouping changes the transaction boundary.
