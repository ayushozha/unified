# CI-03 · Return unused guest quota after failed shared writes

A backing failure previously consumed a 4,096-byte block although the file was still empty. Delay publication until writing succeeds. On failure, refund only the new reservations. Oversized backing requests report EFBIG.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Compute the writable prefix and reserve blocks in order. No copy of the full file or its range map is needed. | The guest budget returned to the original 2,048 bytes of metadata after each failure. Process footprint and RSS in bytes were 2,769,280 and 6,569,984 on the valid path, 2,818,432 and 6,619,136 with rejections. |
| Determinism and branch isolation | Existing blocks are never refunded on failure. Reads at the old end and the old file size survived a failed extension. | All 10,250 successful guest reads matched their writes. File size was 8,388,616 bytes and each run reported exactly 8,200 sectors. |
| Security and escape surface | Failing writes cannot permanently exhaust an otherwise empty file budget. A host provider must still implement its own safe I/O. | The test forces zero backing quota, retries repeatedly, overlaps an existing block and then releases the entire filesystem. |
| Cross platform parity | The accounting is common to all shared providers. The over-capacity case is specific to Darwin. | Both macOS arm64 and Linux x86-64 passed the 54 library tests available on each. Linux arm64 was not run. |
| Compiler tier compatibility | No engine dependency or generated interfaces changed. | The WLK dependency check and all kernel tests passed. |
| Api and abi stability | Signatures are unchanged. FileTooLarge maps to EFBIG instead of ENOMEM. Other backing errors retain the previous translation. | Verified the returned guest error through pwrite64 and checked the final size and allocation through statx. |
| Hot path latency impact | A successful multi-block write now publishes one merged range. The comparison adds a deliberately failing syscall per step. | Median was 5,625 ns per write/read pair and 6,416 ns including rejection. The corresponding p99 values were 18,042 and 16,417 ns. This measures extra work, not a pre-patch performance comparison. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- All ten shared-data tests passed. Two new regression tests had failed before the change.
- 37 memory filesystem tests passed on macOS.
- 17 shared-page tests passed on macOS.
- 54 Linux tests passed including failure and retry.
- 1,303 kernel tests passed with nine opt-in measurements ignored.
- All kernel targets checked.
- The kernel and performance driver passed lint.
- Both libraries passed lint.
- The driver measured 5,125 failed oversized writes without a leaked block.

This fixes guest accounting. It cannot reverse arbitrary side effects inside third-party providers that perform a partial write before reporting failure.
