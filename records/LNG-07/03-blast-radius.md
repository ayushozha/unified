# LNG-07 · Exact polynomial grading inside WASIX

Provision pinned SymPy and mpmath wheels in private guest storage. Grade a batch of bounded univariate polynomial answers over rational coefficients after one interpreter import.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Guest provisioning checks byte counts and SHA-256 before sending each wheel to guest Python. Each batch has size and expression bounds. | Verified corrupted and truncated wheels, batch size, depth, magnitude and degree checks. Memory is sampled in the host after return, so it does not capture peak guest usage. Median final physical footprint and RSS were 341,755,008 and 575,389,696 bytes, then 366,625,944 and 206,864,384 bytes. |
| Determinism and branch isolation | Results distinguish a wrong answer, an invalid answer and an unusable reference. | Verified 20 mixed rows in one batch and a valid call following four failures. Results agree with independent labels. |
| Security and escape surface | Guest execution is offline, with no host mounts. Only the preparation command downloads pinned PyPI artifacts. The guest constructs a bounded polynomial from allowed syntax. | Checked invalid Python expressions, symbolic denominators, zero denominators, negative powers and oversized coefficients. The host must trust the manifest and guest code. |
| Cross platform parity | Pure wheels use the stock WebC selected by digest, imported through zipimport. | Validated macOS arm64, host CPython 3.12, guest CPython 3.13.0. Linux hosts have not been tested. |
| Compiler tier compatibility | No compiler or package bytes are rewritten. The binding uses its usual WASIX engine. | Ran the same local native SDK for every trial. Only the default compiler was measured. |
| Api and abi stability | This is a standalone image in the Python SDK examples directory. No C or WASIX ABI change. | Verified SymPy 1.14.0 and mpmath 1.3.0 and high precision square root arithmetic. |
| Hot path latency impact | The unit of work is a group of three answers. Compare three launches with one launch per group. | Setup includes a retained module cache. Five warm samples per path are insufficient for a stable tail estimate. Warm p50 / p95 / p99 were 17,063,211,750 / 18,075,474,917 / 18,075,474,917 ns, then 6,024,377,708 / 7,125,003,375 / 7,125,003,375 ns. Throughput was 0.06 and 0.17 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 3 installed image tests passed against the local WASIX Python package.
- Ruff passed on the implementation, tests and benchmark.
- Formatting passed for the changed Python files.
- Expanded a quadratic and evaluated a square root with real guest packages.
- All 36 grades matched the expected results, including one invalid expression in each group of three.

Each batch imports SymPy in a new guest process. No cross-request interpreter snapshot is claimed. The exact checker covers polynomials in x only. General identities, floating-point tolerances and arbitrary functions are out of scope.
