# AGT-25a · Host tool grants in restricted environments

Require an explicit host_tools list for restricted worlds. Validate the complete host map at launch and check each guest request before dispatch or replay. Calls that omit a manifest retain the previous behavior.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Store names in the manifest's ordered set. Borrow each decoded name during the exchange. | Tested the byte length boundary and overlong UTF-8 names. No new guest memory or memory mapping changes. Final physical footprint and RSS were 504,448,152 and 662,749,184 bytes, then 487,802,056 and 533,479,424 bytes. |
| Determinism and branch isolation | Recorded data must not supply permission to a new session. | Replaying a formerly permitted name without the grant was rejected before its value reached the guest. |
| Security and escape surface | A permitted command and stdin are insufficient to authorize external effects. | Proved exact case-sensitive matching, no implicit wildcard or Unicode folding and no dispatch when a binding was unauthorized. A valid first call does not authorize a different second tool. |
| Cross platform parity | The allowlist uses Rust standard library types. | Exercised on macOS arm64. Linux parity remains unmeasured. |
| Compiler tier compatibility | No compiler changes. | Clippy and the optimized Python binding passed with nightly Rust. |
| Api and abi stability | Restricted manifests must now list permitted host tools. Omitted manifests retain their previous behavior. | The SDK README and RPC guide include migration instructions. Prior command, replay and cancellation tests passed. |
| Hot path latency impact | Check a set membership at each request, including replay. | Both series used a separate offline guest environment. The baseline omitted the manifest and the candidate allowed one function. Primary timings are for live callbacks. Warm p50 / p95 / p99 were 26,125 / 102,625 / 151,334 ns, then 23,375 / 76,541 / 144,625 ns. Throughput was 29388.8 and 29775.48 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- All five native manifest tests passed.
- Ten guest checks passed against the optimized binding.
- Thirty prior command, callback and cancellation cases passed.
- Clippy passed for the SDK binding.
- Clippy passed for the manifest crate and its tests.
- Ruff passed on the changed Python files.
- Formatting passed on the changed Python files.
- Each policy path matched 320 live host calls and 320 replayed replies. The guest used the same request sequence and produced one byte-identical recording across both configurations.

The tool's implementation and its credential handling are still trusted. These permissions do not authorize any direct socket. Network transport and credential projection are separate.
