# RL-25a · Keep private grading separate from rejected requests

Detect denied interpreter and private-file requests at the existing restricted tool boundary. Mark only that branch ineligible for credit. Treat a changed interpreter as an infrastructure error.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | Store fixed-size interpreter references and category codes on the session. Do not retain rejected command bodies. Measure each worker after startup and release of the last snapshot. Final physical footprint and RSS were 945,907,368 and 1,090,052,096 bytes, then 946,718,388 and 1,090,887,680 bytes. |
| Determinism and branch isolation | Isolation | Restore a clean sibling after each denied case and check its score. Check the public responses from a clean sequence and the private grades at both ends of the run. |
| Security and escape surface | Security | Maintain the restricted grammar. Validate built-in identity and branch status before grading. Only category names can cross the private report boundary. Invalid state aborts instead of producing a reward. |
| Cross platform parity | Platform | Test the Python logic on the host and the separately compiled macOS ARM64 worker running WASIX Python. No process-wide tracing hooks or host-level restrictions. |
| Compiler tier compatibility | Compiler | The interpreter runs the checked Python sources inside the same stock guest. There are no compiler, memory layout or code generation changes. |
| Api and abi stability | Compatibility | Keep the worker protocol and public commands unchanged. Ordinary invalid service inputs preserve component scores, and explicitly denied requests cannot receive credit. |
| Hot path latency impact | Latency | Compare the separate prior and current release executables on 128 clean commands each in both orders. Include local pipe time and the live guest turn. Exclude restore and private scoring. Warm p50 / p95 / p99 were 28,190,000 / 49,242,583 / 51,645,375 ns, then 26,894,959 / 45,623,958 / 49,310,542 ns. Throughput was 31.58 and 33.57 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Built the optimized worker.
- The enabled optimized Rust tests passed. Ignored workload tests are separate.
- No new Clippy findings on added lines. Existing warnings remain.
- The Python integration checks passed with the rebuilt release worker.
- Ruff passed.
- Formatting passed.
- All 512 clean commands and eight private grades matched across four workers. Forty denied fixtures ran against the rebuilt native worker and a clean sibling retained full credit.

The tests use controlled, benign denial fixtures in a restricted language. They do not establish protection for arbitrary Python execution or substitute for independent model evaluation.
