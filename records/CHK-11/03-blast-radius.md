# CHK-11 · Selectively discard changed pages in a private Linux branch

Allow an explicit rewind request to keep clean private-file pages resident. Read pagemap in fixed chunks and coalesce private and swapped pages. Fully restore when selective reset is unavailable.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | Only inspect a quiescent private view of an intact matching origin. Use 4 KiB scratch storage and at most 64 discard runs. Check range boundaries and discard failures. Host numbers describe the QEMU process. Final physical footprint and RSS were 427,017,416 and 457,179,136 bytes, then 427,910,308 and 458,096,640 bytes. |
| Determinism and branch isolation | Isolation | Concurrent sibling writes must rewind independently. Probe a separate private page, verify the descriptor owner on every use and avoid process-wide dirty state. Hash parent and siblings across all cycles. |
| Security and escape surface | Security | The scan needs no physical address information or special capabilities. Reject ambiguous mappings and missing or inherited procfs readers. A failed discard triggers a complete rewind. |
| Cross platform parity | Platform | Run correctness cases on both Linux targets. macOS and unavailable Linux kernels fall back to ordinary restore. Measure only virtualized ARM Linux. |
| Compiler tier compatibility | Compiler | The optional restore path operates at the engine boundary. It leaves guest code and all Wasm lowering unchanged. |
| Api and abi stability | Compatibility | Keep the existing default. The optional methods report Some(page count), including zero, only on a selective restore. A successful complete restore returns None. Preserve explicit size errors. |
| Hot path latency impact | Latency | Scanning the mapping trades pagemap reads and range calls for fewer clean-page faults. Compare sparse cycles and cycles followed by one read per page. Retain the full path for sparse workloads. Warm p50 / p95 / p99 were 6,084 / 9,000 / 11,250 ns, then 9,083 / 11,917 / 14,250 ns. Throughput was 155180.03 and 106309.03 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 84 VM library tests passed on macOS ARM64.
- Six world slot tests passed on macOS ARM64.
- 20 memory checks passed under x86-64 emulation, one measurement ignored.
- 20 memory checks passed with hardware virtualization, one measurement ignored.
- Zero new Clippy findings, five existing locations.
- The Linux modules passed rustfmt.
- Both Python runners passed Ruff.
- Both runners passed formatting.
- All working sets matched. The Linux test checked exactly three dirty pages at every selective rewind.

An immutable file origin is required for selective discard. This path does not infer dirty pages for arbitrary anonymous memory or change the default restore choice.
