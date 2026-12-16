# SDK-01 · An installable Python SDK with pinned checkpoint views

One macOS arm64 wheel passed ten tests each on CPython 3.11, 3.12 and 3.14. World state stays in Rust. A Python memoryview borrows immutable guest memory and keeps the checkpoint alive.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | PyBuffer_FillInfo owns a reference to the frozen exporter until release. Writable requests are refused. | After dropping all original Python handles and collecting garbage, a second view stayed readable. Median final physical footprint and RSS were 55,067,296 and 87,031,808 bytes, then 16,450,136 and 48,480,256 bytes. |
| Determinism and branch isolation | Fork and rewind delegate to the Rust program. Detached calls operate on independent branch state. | Four workers verified 256 calls, followed by a check of the untouched root. Foreign restores and failed calls preserved state. |
| Security and escape surface | Only immutable checkpoint bytes are shared. Parameter types come from the compiled export. No address is exposed. | Tests rejected writes, overflows, missing functions, wrong arity, invalid modules, imports, fuel exhaustion and traps. |
| Cross platform parity | The stable buffer ABI requires Python 3.11 or later. | The same arm64 macOS wheel installed into clean environments with CPython 3.11, 3.12 and 3.14. Linux x86-64 and arm64 wheels were not tested. |
| Compiler tier compatibility | PyO3 delegates compilation and execution to wasmer-world. | The Cranelift driver ran inside each interpreter without an external service. |
| Api and abi stability | This adds wasmer-rl and leaves the existing wasmer-sdk module and its command API untouched. | The wheel was imported under isolated Python outside the source tree. The README example passed. |
| Hot path latency impact | Acquisition excludes hashing. Full-snapshot SHA-256 work dominated the verified throughput. The borrowed path had lower acquisition latency but lower throughput when hashing every byte. | The development wheel held 32 one-MiB views or copies and produced an identical digest in every process. Warm p50 / p95 / p99 were 18,084 / 85,209 / 141,041 ns, then 375 / 10,375 / 49,500 ns. Throughput was 2,339.12 and 2,135.95 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 10 tests passed against the installed CPython 3.12 wheel.
- 10 Python tests passed on the minimum version, CPython 3.11.
- 10 Python tests passed against the same wheel on CPython 3.14.
- The Python guide ran against the installed package.
- All 9 Rust integration tests passed.
- The Rust guide passed as executable documentation.
- Both crates checked successfully.
- Both crates passed lint with warnings denied.
- Strict Rust documentation build passed.
- All ten processes verified 257 full one-MiB images per process, with 32 buffers retained during the final measurement.

Uses an immutable snapshot in the same process. No writable host mapping, remote service or published Python package. Performance measurements used a local development wheel.
