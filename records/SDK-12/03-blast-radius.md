# SDK-12 · Compressed local recovery

Rust and Python can now save and restore compressed local world checkpoints, including episode state and private globals.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Bound the file and metadata before decompression, then check committed pages against configured and module limits. | The engine and SDK restored grown memory and rejected a sparse 1 GiB file. Median final physical footprint and RSS were 15,647,296 and 48,201,728 bytes, then 16,089,664 and 48,742,400 bytes. |
| Determinism and branch isolation | Bind the identity to source bytes and limits. Commit the image and episode state only after validation. | A second interpreter restored and advanced an episode. A terminal checkpoint remained terminal. |
| Security and escape surface | Trusted local archives only. A checksum detects accidental corruption. Files may contain guest data and require a private directory. | Tested truncation, changed checksum, wrong program, different limits, missing file, excessive metadata and failed publication. |
| Cross platform parity | Engine version and architecture checks apply before restoring. | macOS arm64 passed on CPython 3.11, 3.12 and 3.14. Linux untested. |
| Compiler tier compatibility | Recompile the original module. No compiled code is read from the checkpoint. | Cranelift passed. Other compilers untested. |
| Api and abi stability | The original archive reader remains compatible. The SDK uses an additive bounded parser. | Four engine regressions and every SDK test passed. |
| Hot path latency impact | Restoring from disk entails additional decoding. Use in-memory rewind inside hot loops. | The median read and step took 58 microseconds compared with 17 for an in-memory rewind and step. OS file caching may reduce the file cost. Warm p50 / p95 / p99 were 16,625 / 21,375 / 37,916 ns, then 58,292 / 71,584 / 127,875 ns. Throughput was 54,573.29 and 16,171.75 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 25 tests passed against the installed CPython 3.12 wheel.
- 25 Python tests passed on the minimum version, CPython 3.11.
- 25 Python tests passed against the same wheel on CPython 3.14.
- The Python guide ran against the installed package.
- All 17 Rust integration tests passed.
- The Rust guide passed as executable documentation.
- Both crates checked successfully.
- Both crates passed lint with warnings denied.
- Strict Rust documentation build passed.
- Four engine checkpoint tests passed.
- 10,250 restore-and-step operations matched the expected state digest.

Trusted local archives only. Exact source bytes, resource limits, architecture and compatible engine are required. The file is unencrypted. The directory entry is not explicitly synced.
