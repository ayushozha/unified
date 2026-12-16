# LNG-06 · Compiled Pydantic validation inside WASIX

Pinned Pydantic and pydantic-core under guest CPython 3.13. The loader unpacks images containing native modules in the private guest after verifying all bytes.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Install wheels once per guest. Importing native modules adds memory overhead. | Both modes shared the same sandbox. The final footprint reflects host caching and excludes measurements of peak memory and compression. Final physical footprint and RSS were 531,547,384 and 760,643,584 bytes, then 535,201,016 and 764,297,216 bytes. |
| Determinism and branch isolation | Return structured errors without persisting validator state between calls. | Checked strict booleans, strings, extra fields, missing fields, malformed input, lower and upper bounds and recovery. Compare error locations and types independently of order. |
| Security and escape surface | Only allow pinned WASIX CPython 3.13 downloads with exact package URLs. Do not load these modules on the host. | Unexpected hosts, version tags and query strings were refused. The package files and scripts are trusted build inputs. Execution stays offline. |
| Cross platform parity | Use the Wasmer Python registry target and the existing WebC interpreter. | Verified CPython 3.13.15 on macOS arm64. Linux hosts remain untested. |
| Compiler tier compatibility | Load the compiled extension in the guest using the default native backend. | Read the WebAssembly header from the imported pydantic-core 2.46.4 module. Other compilers were not tested. |
| Api and abi stability | Existing pure Python bundles still use zip imports. No host ABI changes. | All three previous SQLAlchemy tests passed after the loader change. |
| Hot path latency impact | Compare rebuilding a TypeAdapter with reuse inside a fresh interpreter for each mode. | Measured 256 warm records per mode. Timings exclude Python startup, package extraction and host transport. Warm p50 / p95 / p99 were 156,792 / 226,792 / 423,792 ns, then 8,458 / 9,500 / 10,792 ns. Throughput was 5890.33 and 122701.15 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 3 integration tests passed with the installed local SDK.
- Ruff passed on the changed Python files.
- Formatting passed on the changed Python files.
- All 514 results matched across two modes, with 64 valid and 193 rejected records in each.
- The documented example passed.
- SQLAlchemy regression suite passed.
- Package length and digest verification passed.

This verifies the specified WASIX package combination. The loader does not resolve arbitrary dependencies. Performance applies to this schema and mix of input records.
