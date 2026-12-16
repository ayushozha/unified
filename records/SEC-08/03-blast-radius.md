# SEC-08 · Offline package and command permissions

The optional JSON manifest pins each package and dependency by SHA-256 before loading. It restricts top-level launches, input, the private workspace and internal networking. Absent grants deny access when a manifest is supplied.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | A manifest holds validated names and hashes. The SDK checks borrowed package bytes before writing temporary files. | Tested missing grants, an unapproved extra package and a rejected dependency. Memory includes run caches. No long-duration leak claim. Median final physical footprint and RSS were 202,261,296 and 284,852,224 bytes, then 120,636,232 and 300,335,104 bytes. |
| Determinism and branch isolation | Permissions belong to one command environment. They do not alter numeric snapshot state. | Ran commands with and without private workspace and verified the actual guest directory. All admitted output matched. |
| Security and escape surface | Trusted packages control their internal code. The entrypoint list constrains host launches only. External networking and host mounts remain off. | Verified allow and deny with actual guest sockets, command aliases, unknown network values and empty stdin. A pinned digest must come from a trusted source. |
| Cross platform parity | The parser uses portable Serde and RustCrypto. The binding uses the native sandbox. | Tested macOS arm64 and CPython 3.11, 3.12 and 3.14. Linux behavior remains unverified. |
| Compiler tier compatibility | The loader checks package identities before handing them to the compiler. | Used the default native compiler. Other compiler tiers were not exercised. |
| Api and abi stability | Existing callers can omit the manifest. No C API or WASIX ABI change. | All installed Python tests, the Rust SDK suite and the native policy tests passed. |
| Hot path latency impact | Compare an identical coreutils invocation with implicit and explicit grants. | The archive hash is checked once at open. Each trial includes 100 warm invocations. The ordering can favor the second trial. Warm p50 / p95 / p99 were 78,609,083 / 90,868,125 / 96,926,000 ns, then 79,012,333 / 110,388,500 / 158,901,666 ns. Throughput was 12.54 and 11.89 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 44 tests passed against the installed CPython 3.12 wheel.
- 44 Python tests passed on the minimum version, CPython 3.11.
- 44 Python tests passed against the same wheel on CPython 3.14.
- The Python guide ran against the installed package.
- All 24 Rust integration tests passed.
- The Rust guide passed as executable documentation.
- Both crates checked successfully.
- Both crates passed lint with warnings denied.
- Strict Rust documentation build passed.
- All three native policy tests passed.
- The policy crate passed lint with warnings denied.
- All four permission checks passed against the installed extension.
- Both coreutils trials matched all 101 expected lines, with and without explicit grants.

The policy does not constrain programs launched inside an approved guest. It offers disabled networking or sandbox-only loopback. It does not support host mounts, remote registries or external network access. One manual Rust measurement harness stayed ignored.
