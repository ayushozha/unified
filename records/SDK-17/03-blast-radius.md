# SDK-17 · Native world CLI

The local Cranelift CLI now creates, resumes, inspects and benchmarks worlds and verifies recorded runs.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | CLI exits release the runtime. Median sampled peak footprint and RSS were 9,159,256 and 49,168,384 bytes for seeded starts and 9,126,488 and 50,003,968 for restored starts. | The observer sampled the child every two milliseconds and can miss short peaks. |
| Determinism and branch isolation | Every timed transition is rewound and compared with a warm reference. | Seeded and restored starts produced matching observation, reward, step and stop flags. |
| Security and escape surface | Commands accept trusted local programs. Snapshot creation refuses to overwrite a path. | Existing files remained unchanged. Damaged data, invalid counts, a trap and fuel exhaustion failed as expected. |
| Cross platform parity | Cranelift gates the commands and optional dependency. No standalone installer changed. | macOS arm64 verified. Alternate backends, Windows and Linux are untested. |
| Compiler tier compatibility | The guest is compiled once per process. | The local native debug binary compiled real modules with Cranelift. |
| Api and abi stability | The existing dispatch pattern handles these new subcommands. The existing backend support check returns the same boolean directly. | 76 CLI tests passed with the pinned fixture directory, one hosted upload test was ignored. SDK tests passed. |
| Hot path latency impact | Warm latency excludes compilation and disk setup. The benchmark records separate process times. | Fourteen processes checked 1,001 transitions each. Warm p50 / p95 / p99 were 10,917 / 15,208 / 25,083 ns, then 10,708 / 13,125 / 19,167 ns. Throughput was 82,534.86 and 88,727.05 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- The local debug CLI built.
- 69 library tests passed with pinned fixtures. One live upload test was ignored.
- All four existing version tests passed.
- Three native world tests passed using all five subcommands.
- 19 SDK integration tests passed.
- Strict CLI lint passed.
- All CLI targets checked successfully.
- 14,014 checked transitions from seeded and restored starts produced the same SHA-256 digest.

Debug build on macOS arm64. Requires trusted input and a guest with scalar reset and step exports. These command checks carry no release performance guarantee.
