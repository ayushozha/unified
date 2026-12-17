# CHK-12a · Share a frozen Linux heap through sealed private mappings

Capture a paused compact heap once and use private views when creating fresh Linux branches. Discard a private mapping only when returning to that exact immutable source. Preserve byte-copy fallback and guard reservations.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | MAP_FIXED stays within an unpublished page-aligned reservation. No previously exposed base is replaced. Rust ownership closes descriptors and releases the mapping. Compare Linux PSS as well as host counters for the whole virtual machine. Final physical footprint and RSS were 552,625,412 and 582,737,920 bytes, then 426,779,836 and 456,941,568 bytes. |
| Determinism and branch isolation | Isolation | Each private view has its own write state. Check file identity and length. Never restore the original flag after a mutable pointer escapes. Hash the entire parent and each child before and after divergent writes. |
| Security and escape surface | Security | The anonymous file is close-on-exec and sealed against writes, resizing and further seal changes. Retain scrub handling, guard pages and error fallback. A file descriptor remains private to the engine. |
| Cross platform parity | Platform | Linux x86-64 emulation and ARM64 hardware virtualization exercised the kernel path. macOS ARM64 kept its original implementation. The measured Linux guests use two virtual CPUs. |
| Compiler tier compatibility | Compiler | Only backing store management changed. Both guest architectures compiled optimized VM tests. No generated instruction or layout used by compiled Wasm changed. |
| Api and abi stability | Compatibility | Public method signatures and byte-copy behavior on unsupported platforms remain. Fallback when the source changed, no sealed file exists or the reservation differs. |
| Hot path latency impact | Latency | Separate the one-time capture, cold branch allocation, reset, three-page cycle and read-every-page cycle. The warm counters below are three writes, a reset and three checks. Memory pressure can change timing. Warm p50 / p95 / p99 were 70,750 / 87,541 / 98,875 ns, then 6,166 / 9,625 / 12,667 ns. Throughput was 13254.97 and 151255.74 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 83 VM library tests passed on macOS ARM64.
- Six world slot tests passed on macOS ARM64.
- 14 memory checks passed under x86-64 emulation, one measurement ignored.
- 14 memory checks passed with hardware virtualization, one measurement ignored.
- Zero new Clippy findings, five existing locations.
- The Linux modules passed rustfmt.
- Both Python runners passed Ruff.
- Both runners passed formatting.
- All four guests passed the digest and private memory checks.

The times describe memory operations on ARM Linux under hardware virtualization. They do not certify turn latency on production hosts. The Python instance startup path still needs a compatible initialization sequence.
