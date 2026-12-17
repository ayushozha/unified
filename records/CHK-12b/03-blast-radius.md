# CHK-12b · Keep initialization zeroed on Linux Python forks

Allocate the working heap against the frozen origin when possible, blank all nonzero ranges and let the module start normally. Reset the private writes at the existing restore boundary. Share the allocator between the fallible, ordinary and multi-instance paths.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | Only a fresh exclusive reservation receives an image. Clip zeroing to the visible size, coalesce fragmented tails, preserve the guard and never replace an exposed base. Compare incremental branch PSS inside Linux. Host numbers cover the whole QEMU process. Final physical footprint and RSS were 1,575,405,548 and 1,605,001,216 bytes, then 1,506,387,900 and 1,515,847,680 bytes. |
| Determinism and branch isolation | Isolation | An automatic start observes zero and its writes disappear at restore. The eight branches yield distinct hashes covering the SQL dump, virtual files, random state and generator. Check the complete child bytes initially, all live turns, instance cleanup and the unchanged parent. |
| Security and escape surface | Security | No file mappings for private scrubbing or an unrelated snapshot. No early access to parent contents from guest start code. The guest only receives the digested interpreter and root filesystem. |
| Cross platform parity | Platform | Linux ARM64 runs the Python workload in a hardware virtual machine. Emulated x86-64 Linux runs the Wasm start check. macOS ARM64 retains the original memory logic. |
| Compiler tier compatibility | Compiler | Use store tunables for memory style, the same import declaration, and a stock digest-checked interpreter. The compiled Wasm still sees the same address and initial values. |
| Api and abi stability | Compatibility | New memory constructor leaves existing callers unchanged. Both fork paths retain their public signatures and instance limits. A plain allocation works when the image is unavailable. |
| Hot path latency impact | Latency | Capture, initialization, branch creation, full rewind and turn are reported separately. Warm step includes an active SQL-backed Python turn. Verify its full state outside the timer. Zeroing at startup is paid by the measured fork. Each live branch added 12.47 MiB of proportional memory with the image and 34.23 MiB with a blank allocation. Median rewind fell from 536.42 to 69.92 µs. The median fork took 7.48 ms compared with 7.29 ms for a blank allocation, and cold setup also took longer in this sample. The full Python rewind remains above 30 µs. Warm p50 / p95 / p99 were 865,916 / 1,106,542 / 1,487,708 ns, then 590,625 / 803,334 / 1,032,500 ns. Throughput was 1106.5 and 1619.24 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Built the optimized worker.
- The enabled optimized Rust tests passed. Ignored workload tests are separate.
- No new Clippy findings on added lines. Existing warnings remain.
- The Python integration checks passed with the rebuilt release worker.
- The checked Rust modules passed formatting.
- Ruff passed.
- Formatting passed.
- Linux ARM64 with hardware virtualization exercised py_vm::linux_forks::start_.
- Linux x86-64 with emulation exercised py_vm::linux_forks::start_.
- The four ARM Linux timing trials matched native Python across 20,004 resets and turns. Three additional guests verified 768 child states and the parent after each group of eight. The standalone Wasm start test passed on both Linux architectures.
- 84 VM library tests passed on macOS ARM64.
- Six world slot tests passed on macOS ARM64.
- 22 memory checks passed under x86-64 emulation, one measurement ignored.
- 22 memory checks passed with hardware virtualization, one measurement ignored.
- Zero new Clippy findings, five existing locations.
- The Linux modules passed rustfmt.
- macOS ran 5,001 Python and SQLite turns with blank allocation.
- macOS ran 5,001 Python and SQLite turns with image allocation.
- The native reference produced eight distinct stable states.
- After Cargo reused a binary with 20 tests, rebuilt only the VM package. Both binaries contained and passed the two startup cases.
- All 10,002 turns and both interpreter digests matched.
- The Linux x86-64 executable was freshly built from this checkout.
- The Linux ARM64 executable was freshly built from this checkout.
- Observed one mapping of the full heap with blank allocation and nine private views of one sealed file after eight image forks. No addresses were stored in the tracked repository.
- No findings on new lines. Existing code emitted warnings at 43 locations.
- The independent diagnostic passed all 96 cycles. Repeating the same test is part of the benchmark driver.

Warmed local results cover one stock Python and SQLite workload under ARM virtualization. Production timing and full x86-64 Python evaluation remain separate.
