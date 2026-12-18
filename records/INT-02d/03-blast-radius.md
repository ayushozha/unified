# INT-02d · Share a boot image and save displaced guest sessions

Reuse a booted worker for bounded request and reply guests. Preserve displaced state lazily and restore a clean or private image before handing the worker to another checkout.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | Bound the module, pages, table and messages. The reported sample covers the entire driver after sequential runs. Final physical footprint and RSS were 3,998,152 and 13,721,600 bytes, then 4,022,728 and 13,737,984 bytes. |
| Determinism and branch isolation | Isolation | Retain a thread-local executor and weak references. Save live displaced sessions, restore memory, tables and globals, and invalidate failed state before reuse. |
| Security and escape surface | Security | Validate the guest layout before boot. Block imports, start functions, passive segments and hidden tables. Enforce deadlines and fuel including boot. |
| Cross platform parity | Platform | Release mode with the Cranelift backend on ARM64 macOS. No unverified native modules or target-specific calling conventions. |
| Compiler tier compatibility | Compiler | Compile once. Track disjoint 64 KiB spans for requests, standard output and results. Copy replies before the next mount. |
| Api and abi stability | Compatibility | Keep the existing World API. Require a separate import-free reactor interface and bind each live checkout to its worker thread. |
| Hot path latency impact | Latency | One observation spans ten stateful additions including creation and close. Initial setup and first use are separate. Throughput counts complete sessions. Warm p50 / p95 / p99 were 59,792 / 70,542 / 78,292 ns, then 4,833 / 6,500 / 10,458 ns. Throughput was 16412.39 and 191854.61 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 54 passed across the library and integration tests, including nine reactor tests. Six ignored measurement or optional tests.
- Four documentation tests passed.
- Clippy passed. Cargo reports a future compatibility warning in proc-macro-error2.
- Formatting and driver lint passed.
- Forty-one thousand and forty matching partial sums across eight fresh processes.

Sequential three-page counters only. Concurrent workers have separate executors. Interleaved live sessions still require private saved images.
