# SDK-05 · Offline guest commands and Python execution

World.exec calls an existing typed export. World.sandbox opens real local WebC packages for isolated command and Python execution, with offline dependency resolution, explicit limits, binary input and separate output streams.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | A fresh native client and disposable cache own guest state and dependency files. | Tested close twice, refused reuse, guest exceptions and recovery after a real timeout. Compression and long-run leak rates were not measured. Median final physical footprint and RSS were 390,399,224 and 646,332,416 bytes, then 408,306,888 and 222,838,784 bytes. |
| Determinism and branch isolation | Command processes intentionally share a private workspace. Numeric worlds retain existing snapshot semantics. | One Python process wrote state that the next read. A Bash guest saw no host-only variable. Repeated command output was checked against a separate oracle. |
| Security and escape surface | The loader runs offline. Names must be safe path components with a semantic version. Packages run without host mounts or external networking. | Checked invalid packages, malformed names, literal shell arguments, separate truncated output, exit 7 and missing commands. Only load packages trusted for this environment. |
| Cross platform parity | The binding uses the native SDK and a threaded Tokio runtime for dependency loading. | Verified on macOS arm64. Guest CPython 3.13. Host CPython 3.11, 3.12 and 3.14. Linux builds were not exercised. |
| Compiler tier compatibility | The wrapper delegates compilation and process execution to the bundled engine. | Tested the default native compiler. Alternate backends are unverified. |
| Api and abi stability | The typed alias and command environment are additive. Numeric snapshot files, C API and WASIX ABI are unchanged. | Installed the wheel outside the source tree. The full Python suite and Rust guide passed. |
| Hot path latency impact | Compare explicit guest Python invocation to exec_code using the same warmed package. | Each invocation launches a fresh guest. Caches may favor the second trial. The initial open and warmup are recorded separately. Warm p50 / p95 / p99 were 1,020,701,583 / 1,045,367,042 / 1,047,200,208 ns, then 1,029,712,000 / 1,551,063,750 / 1,624,324,208 ns. Throughput was 0.95 and 0.86 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 40 tests passed against the installed CPython 3.12 wheel.
- 40 Python tests passed on the minimum version, CPython 3.11.
- 40 Python tests passed against the same wheel on CPython 3.14.
- The Python guide ran against the installed package.
- All 24 Rust integration tests passed.
- The Rust guide passed as executable documentation.
- Both crates checked successfully.
- Both crates passed lint with warnings denied.
- Strict Rust documentation build passed.
- All 66 guest launches produced the expected output in two sequential trials of 33.

The command environment does not implement numeric snapshots or numeric fuel budgets. Timeouts can leave earlier writes in the workspace. The native extension emitted a macOS linker warning about compact unwind encoding. The timing comparison uses a development wheel and does not predict release performance. One pre-existing manual Rust harness remained ignored.
