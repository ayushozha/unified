# RL-12f · Operate a live incident with bounded tool turns

Each JSON string selects one SQL query, Python operation, file repair, public test or submission. A rejected command consumes a market tick. The live connection retains its original transaction and limits.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | The parser caps the input at 4,096 bytes, responses at 8,192 bytes and query results at eight rows. SQL work and expression sizes are bounded. One working set is held per guest. Host compression may affect memory samples. Final physical footprint and RSS were 497,845,304 and 573,849,600 bytes, then 497,402,912 and 573,407,232 bytes. |
| Determinism and branch isolation | Isolation | Rewinding a child discarded the rejected query, tick, failed attempt and subsequent reads. The parent retained its own ledger, model state and files. Submitting closes the session to further input. |
| Security and escape surface | Security | The guest accepts one listed operation, a checked service function or a read against the public schema. Python operations are bound through an AST. No caller-controlled text is evaluated on the host. Public tests do not determine private grades. |
| Cross platform parity | Platform | Both paths ran in the same WASIX stack on macOS arm64. Linux x86_64 and arm64 are unmeasured. |
| Compiler tier compatibility | Compiler | The text reference constructs a trusted wrapper with integer byte values. Normal turns use the existing byte call. Native compiler flags are unchanged. |
| Api and abi stability | Compatibility | The additional session leaves numeric actions and the other Python image entry points available. SQL controls are temporary and assume a dedicated application connection with no preinstalled callbacks. |
| Hot path latency impact | Latency | Both paths execute full business turns. The small median difference does not establish a speedup. The byte path had a slightly higher p99. The comparison excludes sampling, initialization, testing and private grading. Warm p50 / p95 / p99 were 21,720,500 / 23,817,750 / 24,721,625 ns, then 21,481,791 / 23,800,583 / 25,137,334 ns. Throughput was 45.99 and 46.47 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 149 host checks passed.
- The full guest branch and submission test passed.
- Existing public service tests passed on all nine cases.
- Eight unit tests and the fleet integration test passed.
- No new diagnostics on changed lines.
- Rustfmt passed.
- Ruff passed.
- Formatting passed.
- All 144 public calls and the final state digests matched.

These commands intentionally support a bounded subset of Python and read-only SQL. There are 71 warm samples per transport. This test does not establish policy learning.
