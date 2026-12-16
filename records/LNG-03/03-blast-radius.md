# LNG-03 · Pandas and DuckDB inside the Python guest

Process nullable integer data with pandas and native DuckDB in WASIX. Compare sorted grouped counts and sums without a host database.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Native extension lifetime | The image unpacks three WASIX extensions and their Python dependencies inside the private workspace. Memory was sampled from the host after each guest returned. Compilation, caches and other processes can affect these totals. Peak usage and compression during each run were unmeasured. Final physical footprint and RSS were 2,291,469,456 and 2,135,654,400 bytes, then 2,180,517,224 and 2,314,747,904 bytes. |
| Determinism and branch isolation | Independent DataFrame updates | Two shallow copies changed different rows without changing one another or the original frame. This checks pandas copy-on-write in one interpreter. It makes no claim about VM checkpointing. |
| Security and escape surface | Data and SQL | Queries use a fixed statement and an in-memory connection with external access disabled. Reject booleans, non-integral values and batches that could overflow the column sum. Registration is cleared in a finally block. |
| Cross platform parity | Platform coverage | Verified on macOS arm64 with pinned CPython 3.13 WASIX builds. Linux x86_64 and arm64 remain untested here. |
| Compiler tier compatibility | Compiler and extension coverage | The installed development SDK ran native pandas 3.0.4, NumPy 2.5.1 and DuckDB 1.5.5+wasix.2. No comparison across compilers. |
| Api and abi stability | Interface | A separate image accepts JSON pairs of text and nullable integers and returns grouped counts and totals. It leaves Rust, Python SDK, C and WASIX interfaces unchanged. |
| Hot path latency impact | Query latency | Measure 32 warm queries per engine over the same changes to a 512-row frame. DuckDB times include view registration and removal. Interpreter startup and imports are excluded. For this small workload, DuckDB took 10.2 times as long at the median. Warm p50 / p95 / p99 were 945,667 / 1,900,208 / 1,960,583 ns, then 9,685,833 / 11,308,000 / 11,540,041 ns. Throughput was 942.68 and 103.53 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 3 integration tests passed with the installed local SDK.
- Ruff passed on the changed Python files.
- Formatting passed on the changed Python files.
- Both engines matched the independent reference on all 528 grouped rows across 66 queries.
- The documented example passed.
- Verified five package files and the interpreter.

The timing compares two different ways to aggregate the same in-memory frame. Cold compilation and import can take minutes. Compression and background load could affect measurements. No general SQL service, arbitrary user queries or cross-platform claim.
