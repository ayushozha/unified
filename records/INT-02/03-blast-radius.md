# INT-02 · Pydantic Monty lookups inside a live WASIX guest

Provide the synchronous checkout and feed_run interface for JSON values and named tools. Use a fresh offline Python command per session and keep the same interpreter for successive feeds.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | One worker and command per open session. Limit requests and replies to 64 KiB each. | Tested oversized values, print limits and cleanup after a timeout. The upstream worker runs in a separate process excluded from the measurements. No total-memory comparison is possible. Final physical footprint and RSS were 28,541,480 and 42,500,096 bytes, then 474,121,392 and 741,097,472 bytes. |
| Determinism and branch isolation | One guest namespace per checkout. Previous feeds are never evaluated twice. | Compared globals, deferred names, keyword arguments, user functions and two independent sessions with Monty 1.7.0. |
| Security and escape surface | Only the current mapping may supply a callable. All request data is untrusted. | Rejected unavailable callbacks, omitted host error text and refused reuse of an old alias without a fresh grant. Host handlers need their own deadlines. |
| Cross platform parity | This adapter uses the Python SDK without a host filesystem mount. | Tested macOS arm64 only. Linux parity remains unmeasured. |
| Compiler tier compatibility | Python is compiled in the supplied WASIX guest. | The native module came from the optimized RL-23 build, unchanged here. Other compiler backends are unmeasured. |
| Api and abi stability | The adapter adds imports under wasmer_rl.monty and no native interface changes. | Verified both implementations against identical cases including print output before errors. Monty worker controls, mounts, snapshots and arbitrary Python objects are outside the adapter. |
| Hot path latency impact | Checkouts and warm feeds are slower with this isolated CPython path. | Median checkout was 2.49 s in WASIX. The upstream handle opened in about 0.54 ms. Cost can shift into the first request. Warm feeds were about 6.4 times slower at the median. Warm p50 / p95 / p99 were 44,000 / 115,584 / 310,500 ns, then 283,000 / 1,205,750 / 1,778,500 ns. Throughput was 17886.57 and 2660.1 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 20 tests passed with the changed Python package and optimized native module.
- one external call, two feeds, saved tape.
- Ruff passed on the changed Python files.
- Formatting passed on the changed Python files.
- All 60 feeds per runtime produced the same host requests, returned values and final digest across three independent sessions.

The supported API is the synchronous external_lookup path for JSON-compatible data. A session has a total deadline and at most 63 post-start exchanges. Session tapes can contain source and arguments. The release native extension was used with staged Python source. The benchmark excludes worker memory outside the host process.
