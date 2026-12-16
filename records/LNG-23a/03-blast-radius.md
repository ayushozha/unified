# LNG-23a · Offline shell and file editing

A private WASIX workspace now runs Bash, coreutils, ripgrep, sed, awk, jq, patch, diff and tar from verified packages. Repacking four original modules removes conflicting /bin mounts.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | The pipeline uses substantially more physical memory than direct calls. | Samples ranged from 760.0 to 760.4 MB between actions 21 and 61 in the pipeline. Neither peak memory nor compression was measured. Final physical footprint and RSS were 116,310,904 and 369,541,120 bytes, then 759,989,832 and 1,062,862,848 bytes. |
| Determinism and branch isolation | Each context owns its workspace and extra commands share files only inside it. | Two contexts did not share files. Compared both modes in separate host processes and checked all numeric results. |
| Security and escape surface | Restrict direct entry points, verify files and provide no host files, credentials or network. | Modified archives and undeclared direct commands were denied. A trusted shell can still call guest binaries. Check untrusted archive contents separately. |
| Cross platform parity | Guest binaries are portable WASIX modules. | Tested only on macOS arm64. Linux hosts are untested. |
| Compiler tier compatibility | Use the native default compiler and unmodified executable bytes. | No tests on alternate compiler backends. Reassembled twice with matching SHA-256. |
| Api and abi stability | Add Python helpers and manifests without changing the runtime ABI. | Tested a real pipeline, malformed JSON, ordinary no-match exit codes and archive extraction with timestamp restoration disabled. |
| Hot path latency impact | Measure the cost of piping commands in Bash. | 60 warm actions per mode, excluding cold start. The median pipeline used less time but several times the physical memory. Disk caches can influence the second process. Warm p50 / p95 / p99 were 108,064,083 / 122,440,666 / 156,067,292 ns, then 92,932,959 / 98,814,333 / 150,975,417 ns. Throughput was 9.04 and 10.6 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 4 integration tests passed with the installed local SDK.
- Ruff passed on the changed Python files.
- Formatting passed on the changed Python files.
- All 122 outputs matched, with identical aggregate digests for 61 direct and 61 piped operations.
- All package pins and the assembled archive digest matched.
- The documented example produced 20.

This is partial coverage of LNG-23. Git and dash are still pending. The time and memory figures reflect a single host. Restoring file timestamps with plain tar extraction failed. The documented -m option preserves file contents without attempting this unsupported operation.
