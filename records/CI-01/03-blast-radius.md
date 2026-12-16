# CI-01 · Keep descriptor operation names in native traces

The unchanged Bash test passed after the Linux runner included its operation name. All 70 native unit and smoke cases passed. Across 202 real poll launches the two releases agreed byte for byte with direct Linux execution.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | The label is a static string selected inside the existing trace guard. No new handles or guest buffers. | Maximum Linux child RSS was 19,604 KiB before and 19,508 KiB after. VM physical footprint was 1,317,226,416 and 1,312,294,856 bytes, while RSS was 1,715,175,424 and 726,532,096 bytes. Compression or reclamation may affect host RSS. No memory saving is inferred. |
| Determinism and branch isolation | The table reads only the call number. It cannot mutate guest state. | Both release runners and direct Linux produced the same SHA-256 across 101 launches per runner. Quiet and traced output matched. |
| Security and escape surface | Only fixed labels are added. No paths, arguments or guest-controlled data are appended. | Tests covered unknown, negative, maximum and unrelated numbers. The handling of all descriptors and raw signed status is untouched. |
| Cross platform parity | The changed runner already targets Linux x86-64. The benchmark uses a macOS arm64 host for VM counters. | One emulated Linux CPU ran both binaries. This does not establish arm64 Linux or general engine portability. |
| Compiler tier compatibility | No Wasm compiler code is involved. | Engine boundary check passed for all 22 WLK packages. |
| Api and abi stability | Opt-in trace lines preserve the existing prefix, call number and result, adding a parenthesized operation for supported descriptor calls. Exact whole-line consumers must allow the suffix. | The original Bash test and a separate poll test checked legacy and modern pipe routing. The CLI and guest syscall ABI are unchanged. |
| Hot path latency impact | Quiet mode skips formatting. The emulated release measurements include the launcher and complete program. There is no claim about native throughput. | Median was 183.95 ms before and 183.72 ms after. The p99 increased from 231.97 to 370.64 ms and throughput fell from 5.37 to 5.20 launches per second. The slow tail warrants physical Linux verification before drawing performance conclusions. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Static Bash passed the original file, offset, stdio and trace assertions.
- All 49 smoke and 21 unit tests passed on Linux x86-64.
- Quiet output and traced output matched. The trace identified pipe2 and retained its numeric return.
- All native targets checked with nightly.
- Clippy passed for the Linux target.
- The WLK dependency boundary passed.
- The release comparison verified 202 program outputs and the raw call and operation name in each log.

These checks cover native descriptor diagnostics. No launch capability was promoted. The benchmark module documents how to collect fresh logs in two isolated Linux guests.
