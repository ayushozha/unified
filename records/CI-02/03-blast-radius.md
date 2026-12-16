# CI-02 · Grow live Darwin shared files and account for written pages

All 29 original mapped tests passed on macOS, including the 12 failures on main. The previously failing resident-memory check also passed. A separate filesystem test caught a fourfold overstatement of file blocks on Apple Silicon. File charges now use guest ranges.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | One unlinked, sparse Darwin descriptor reserves at least the wasm32 address range. A mutex protects the logical length. Bounded mincore queries skip sparse holes during clearing. Callers must retain the high-water mark of live mappings. | Both modes held 4,210,688 resident object bytes. The fixed case measured 2,310,528 bytes of process footprint and 3,768,320 RSS. Incremental growth measured 2,326,912 and 3,768,320 respectively. Process samples may omit unmapped pages. |
| Determinism and branch isolation | The same descriptor survives growth. Shrinking zeroes resident and paged-out tail bytes before exposing a new size. Filesystem charges are independent of host page size. | Live aliases saw the same modifications. Sparse truncation, zero extension, a host-page boundary and the 1,024-page query boundary passed. Both measured modes produced the same SHA-256. |
| Security and escape surface | Logical read, write and mapping bounds protect the unused part of the reservation. Hosts with direct descriptor access remain trusted. No guest file paths or host filesystem backing were added. | Oversized writes, beyond-limit resize, empty ranges, overlapping quotas, integer overflow and unlinked mappings were checked. A subsequent change tracks failed writes in the filesystem quota path. |
| Cross platform parity | Darwin uses mincore and one-time sizing. Linux and Android still use their native memfd operations. Native hole seeking retains its Linux-specific test. | 52 library cases passed on macOS arm64 and 53 on emulated Linux x86-64. No Linux arm64 or Android run. |
| Compiler tier compatibility | The host memory provider has no engine dependencies. | The boundary check passed for 22 packages and all 1,303 ordinary kernel tests passed. |
| Api and abi stability | No signatures changed. Darwin resize returns EFBIG above the reservation and allocated reports current resident bytes. Sparse file seeking still uses the default conservative answer on Darwin. | The original kernel tests, direct mapping tests and new host-file budget cases all passed. |
| Hot path latency impact | The benchmark compares a fixed object with 4,097 small growth steps on the patched Darwin provider. The old growth path failed before any data could be written. | Across 20,480 warm operations per mode, median moved from 3,167 to 3,291 ns and p99 from 7,875 to 7,125 ns. The throughput comparison includes hashing. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- All 29 original mapped cases passed on Darwin.
- 17 shared-page tests passed on Darwin.
- 35 memory filesystem tests passed on Darwin.
- 53 tests passed in the Linux guest.
- 1,303 kernel tests passed, with eight opt-in drivers ignored.
- Nightly checked all kernel targets.
- Both libraries passed lint.
- The kernel and measurement driver passed lint.
- 40,970 write/read pairs matched an independent digest in ten fresh processes.

Only the Darwin provider is subject to the new growth limit of 4 GiB or the original object size, whichever is larger. Clearing written pages zeroes the bytes and cannot guarantee immediate physical reclamation. No capability status was advanced.
