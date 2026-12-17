# ENG-13a · Link OmniWorld on Linux and label process memory

Keep the Darwin counter access on macOS. Read PSS and RSS from Linux smaps_rollup with a per-mapping smaps fallback. Add names to the existing stats response.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | The reader works one line at a time and checks conversion to bytes and addition. Test real process counters along with missing and corrupted input. Host values below include the complete hypervisor. Final physical footprint and RSS were 543,229,176 and 573,358,080 bytes, then 543,196,408 and 573,325,312 bytes. |
| Determinism and branch isolation | Isolation | Read only the current process. Confirm a digest of an 8 MiB buffer with the same writes across all four processes. The reading cannot affect simulated time or state. |
| Security and escape surface | Security | Access only fixed self paths. Ignore mapping labels as bytes, including invalid UTF-8. No path or memory contents enter worker output. |
| Cross platform parity | Platform | Build and run the counter tests on macOS ARM64, Linux ARM64 and Linux x86-64. An unavailable reading remains zero. Linux proportional set size and Darwin footprint have different meanings. |
| Compiler tier compatibility | Compiler | Link optimized OmniWorld test binaries for both Linux targets without importing the Darwin symbol. No Wasm ABI or lowering changes. |
| Api and abi stability | Compatibility | Keep the memory pair in bytes. Label the two fields with an additive worker response member. Existing clients continue reading the pair. |
| Hot path latency impact | Latency | Compare a complete smaps read with rollup in the same optimized worker. One thousand warm reads per guest. The timing excludes allocation and mutation. Warm p50 / p95 / p99 were 50,834 / 60,125 / 73,791 ns, then 13,791 / 16,958 / 17,750 ns. Throughput was 20099.48 and 70255.35 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Built the optimized worker.
- 13 Rust tests passed on macOS ARM64. The 29 ignored tests cover separate workloads.
- No new Clippy findings on added lines. Existing warnings remain.
- 14 Python integration tests passed on macOS ARM64 with the rebuilt release worker.
- The checked Rust modules passed formatting.
- Ruff passed.
- Formatting passed.
- Linux ARM64 with hardware virtualization exercised process_memory::. Three tests passed. The timing test runs separately on ARM.
- Linux x86-64 with emulation exercised process_memory::. Three tests passed. The timing test runs separately on ARM.
- Four ARM Linux guests matched the independent 8 MiB SHA-256 and reported valid guest and host counters. Both Linux targets exercised the same process reader.

Full Linux agent execution and training remain separate from worker linking and process readings. The counters can be unavailable on kernels with restricted procfs.
