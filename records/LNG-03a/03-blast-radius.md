# LNG-03a · Lookup for imported WASIX functions

Build one list of import positions per library and share it across graph copies. Check the import position before using a dense fixup, fall back to a search for sparse lists and reject invalid providers.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Retained index | The shared array holds one usize per imported function. This adds 8 KiB of entries for 1,024 functions on arm64 plus fixed overhead. Both measurement paths retain it. Compression and peak memory were unmeasured. Final physical footprint and RSS were 4,719,000 and 8,568,832 bytes, then 4,669,836 and 8,527,872 bytes. |
| Determinism and branch isolation | Branch behavior | Clones share immutable import positions. Fixups remain in their existing library. The mixed case checks every result against an independent expected ordinal. |
| Security and escape surface | Bounds and types | Invalid provider modules and missing functions return errors. Existing signature, cycle and visibility checks remain in place. Sparse weak imports still need a search. |
| Cross platform parity | Portability | Measured macOS arm64. Linux x86_64 and arm64 were not run. The timing driver samples Darwin process counters. |
| Compiler tier compatibility | Compiler coverage | The optimized Rust test uses nightly. Strict lint passed on pinned 1.99 for every target and nightly for the library. Nightly also flags five older boxed futures in the test suite. No cross-tier comparison was made. |
| Api and abi stability | Interface | Only the private library graph changes. Public WASIX, Rust, C and Python contracts stay unchanged. |
| Hot path latency impact | Sweep latency | A warm step resolves 2,048 indices in the synthetic dense library. The result excludes compilation, alias chasing and Python execution. Warm p50 / p95 / p99 were 2,854,541 / 4,198,709 / 4,941,042 ns, then 1,958 / 2,208 / 3,708 ns. Throughput was 334.15 and 495396.3 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 56 passed. The ignored timing test ran separately.
- Library strict lint passed.
- Strict lint passed on all targets on the pinned toolchain.
- Benchmark lint passed.
- All 264 sweeps passed.
- Matched the output from the pandas and DuckDB guest before and after rebuilding the local SDK.

Both paths store the index. This measures the inner lookup only. Cold compilation, sparse lists and whole guest startup need separate measurements. Nightly strict lint still reports five existing test warnings. Linux and compiler tier parity were not measured.
