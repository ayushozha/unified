# RT-03 · Preallocate bounded snapshot storage

A worker can reserve a fixed set of snapshot mappings and handles before pausing a guest. Capture returns busy if the memory is locked or every slot has a reader. The original private capture remains available.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | The pool reserves virtual mappings and a reference-counted handle per slot. It retains idle contents, so use a separate pool per worker and trust boundary. Holding a snapshot, a clone or a weak observer prevents reuse. Page faults and kernel remapping can still occur. Final physical footprint and RSS were 11,403,648 and 12,976,128 bytes, then 11,403,648 and 11,763,712 bytes. |
| Determinism and branch isolation | Isolation | World capture uses the existing globals, table, module and context logic. Recycled memory has only the current accessible prefix. Tests check growth, shrink, retained readers and the last copy after the pool drops. |
| Security and escape surface | Security | The flag for wiping memory at drop is checked under the same memory lock as capture. Such memory must take the private path. This feature adds no unsafe operations. Pools are inappropriate for crossing trust boundaries. |
| Cross platform parity | Platform | macOS arm64 remaps the memory. Five pool tests also passed on emulated Linux x86_64, where the region is copied. Linux arm64 and physical Linux latency were not measured. |
| Compiler tier compatibility | Compiler | This changes the storage of a paused memory, outside generated guest code. The probe tests the native release path. It does not exercise every compiler tier. |
| Api and abi stability | Compatibility | The new Rust methods are optional. Busy is distinct from invalid input and memory errors. The world method consumes its context even on busy. Existing snapshot APIs, C ABI and WASIX imports are unchanged. |
| Hot path latency impact | Latency | Capture includes retiring the oldest image. Verification and page mutation are outside the timer. Reusing mappings does not eliminate platform costs or reserve space for the rest of a world snapshot. This is not a deadline guarantee. Warm p50 / p95 / p99 were 42,083 / 79,334 / 113,792 ns, then 37,333 / 73,666 / 107,417 ns. Throughput was 22471.71 and 24013.04 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 83 VM checks passed, including all five new storage tests.
- Six passed, including a retained pooled world, remount and 2,048 slots on four workers.
- Five Linux pool tests passed under emulation.
- Eight unit tests and the fleet integration test passed.
- No new diagnostics on VM and engine lines.
- No new diagnostics on probe lines.
- Rustfmt passed.
- Ruff passed.
- Formatting passed.
- All 20,002 full captures and released hashes checked.

One rolling window, one mutation per capture and one host. World metadata allocation and guest execution are outside this timer. System page events include other applications.
