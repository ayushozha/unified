# LNG-23 · Local Git inside the offline command image

The verified command bundle now supports real local Git operations with dash, Bash and the editing tools. Git uses the guest worktree and object store. A clean build from both checked source archives produced the same WebC digest.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Process overhead exceeds the size of the files in this experiment. | The batched process had higher final physical footprint and lower RSS. Neither peak memory nor compression was measured. Final physical footprint and RSS were 332,530,816 and 673,939,456 bytes, then 468,173,952 and 443,678,720 bytes. |
| Determinism and branch isolation | Check content IDs independently of timestamps and commit metadata. | Tested empty, binary and ordinary text through both a pipe and the SDK. A second guest could not discover the first repository. Commit dates are not fixed. |
| Security and escape surface | Verify source archives and final bytes. Build without host user configuration. No host mounts or guest networking. | A modified archive failed verification. A literal dash-prefixed path with spaces remained data. The Git executable can run other guest programs, so use fresh contexts for unrelated repositories. |
| Cross platform parity | Build the portable package using wasixcc 0.4.7 and host build tools. | Verified macOS arm64 only. An output digest mismatch on another host stops preparation. |
| Compiler tier compatibility | Use static WASIX zlib, the upstream Git C build and the default native Wasmer compiler. | The standard foreground fallback allowed two commits and full repository integrity checks. Other runtime compilers were not tested. |
| Api and abi stability | No host ABI changes. Git alone gets two source adaptations inside the temporary build directory. | Reading fd 0 as a stream avoided silently hashing an empty file. Calling /bin/git allowed internal commands to execute even with incomplete mode bits. |
| Hot path latency impact | Compare four independent writes with one four-file write. | Fifteen warm groups per mode, excluding creation of the files. Disk caches and OS scheduling can affect results. File contents differ every group. Warm p50 / p95 / p99 were 699,040,375 / 1,052,641,083 / 1,052,641,083 ns, then 175,357,583 / 349,214,333 / 349,214,333 ns. Throughput was 1.33 and 4.75 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 3 integration tests passed with the installed local SDK.
- Ruff passed on the changed Python files.
- Formatting passed on the changed Python files.
- Verified all 128 Git blob IDs against independently encoded content across two runs. Both ordered output digests matched.
- Rebuilt Git and zlib from their upstream distributions and verified the package digest.
- A fresh repository committed the sample file and passed git fsck --full.
- All ten tests for the combined toolset passed.

This validates the local coding workflow. The bundle omits remotes, external templates, signing and optional scripting runtimes. No Git test contacted a host checkout. See LNG-23a and LNG-23b for the component measurements and pipe caveats.
