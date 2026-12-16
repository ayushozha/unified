# INF-09b · Monitor live local worker pressure

The Python worker exposes private process CPU, RSS, job outcomes, capacity, occupancy, HTTP status and request duration on its existing loopback port when enabled. The default remains off.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | The private registry holds bounded histogram buckets and a closed set of status labels. It does not retain individual requests. Process RSS is sampled when scraped. Final physical footprint and RSS were 903,005,624 and 866,828,288 bytes, then 991,151,736 and 1,048,084,480 bytes. |
| Determinism and branch isolation | Isolation | Separate apps do not share counters. Independent runs with and without collection produced the same result digest. |
| Security and escape surface | Privacy | The existing host restriction also protects metrics. The scrape rejects browser origins, does not include user inputs, and adds no listener. This is a local endpoint without authentication. |
| Cross platform parity | Platforms | Tested the loopback server on macOS arm64 only. The optional process metric provider is psutil. No cross-platform latency claim. |
| Compiler tier compatibility | Compilation | The native SDK and compiler are unchanged. The existing optimized SDK ran real WASIX jobs. |
| Api and abi stability | Compatibility | Monitoring uses opt-in imports. The default route worked when both optional monitoring packages were unavailable. Job response fields are unchanged. |
| Hot path latency impact | Latency | Both routes included five fresh WASIX startups. These four warm requests per setting are too few to measure small costs or establish tail behavior. Other applications were active. Warm p50 / p95 / p99 were 3,520,413,125 / 5,314,512,792 / 5,314,512,792 ns, then 3,411,168,166 / 9,480,949,041 / 9,480,949,041 ns. Throughput was 0.26 and 0.2 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- All 47 tests passed including real guest timeout, error, normal completion, busy rejection, blocked origins, registry isolation and counter cleanup.
- Monitoring remained disabled without installing either optional package.
- The loopback CLI advertises the option.
- Ruff passed on the two worker files, tests and measurement driver.
- All four Python files passed formatting checks.
- All ten official client results matched and the collector accounted for the five enabled requests.

The counters cover a single service process. They do not measure an individual guest or merge multiple workers across hosts. Do not expose this loopback listener as a public endpoint.
