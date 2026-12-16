# LNG-08 · pytest and generated examples in WASIX

The coding image runs a real pytest module and Hypothesis examples inside WASIX. A structured report distinguishes passes, assertion failures, skips, empty runs, collection errors and internal errors. Only a nonempty complete run is accepted.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Keep uploaded test modules within 256 KiB and retain at most four bounded diagnostics in the JSON report. | Rejected an oversized module. The runner cleans the temporary test directory after each invocation. No peak memory or compression data. Median final physical footprint and RSS were 351,290,520 and 158,318,592 bytes, then 367,461,552 and 178,044,928 bytes. |
| Determinism and branch isolation | Each invocation starts a fresh interpreter with a deterministic Hypothesis profile and no persistent example database. | Counted 32 unique inputs during one property. Ran a passing suite after a deliberate failure. Guest files persist within one image. |
| Security and escape surface | Test modules run inside a private interpreter with explicit plugin loading, no host mounts and disabled networking. | An invalid module, an empty suite, a skipped suite and a known counterexample all failed the completeness condition. Do not trust a hostile test to judge itself. |
| Cross platform parity | Use universal wheels and the pinned offline Python runtime. | Verified guest CPython 3.13.15 on macOS arm64, host CPython 3.12. Linux and Windows remain untested. |
| Compiler tier compatibility | No runtime code or Python package sources are patched. | The default compiler ran pytest 9.2.0 and Hypothesis 6.150.0. Other compiler backends were not tested. |
| Api and abi stability | New guest tool and package manifest only. No ABI changes. | Importlib mode handled the virtual filesystem. Python faulthandler could not use its signal descriptor, so this runner disables that diagnostic plugin. |
| Hot path latency impact | Compare three individual guest suites with one three-property batch. | Five warm samples per mode give coarse tail data. The module cache persists between trials. Warm p50 / p95 / p99 were 8,234,761,584 / 17,743,510,875 / 17,743,510,875 ns, then 2,205,119,875 / 3,664,585,500 / 3,664,585,500 ns. Throughput was 0.1 and 0.4 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 3 installed image tests passed against the local WASIX Python package.
- Ruff passed on the implementation, tests and benchmark.
- Formatting passed for the changed Python files.
- All 36 generated properties were collected and passed across 24 pytest invocations. The test suite also caught a deliberate counterexample.

The result represents ordinary tests in a guest and does not provide independent attestation. A skipped item, teardown failure or empty run cannot count as complete. The number of properties and the number of generated examples are separate measures.
