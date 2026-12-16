# PAR-05a · Binary calls into a live OmniWorld Python interpreter

Add ThreadWorldPool::call_bytes using the pinned CPython exports and checked guest memory. The caller chooses a byte limit. No Python object address is reused across calls or snapshots.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Reference lifetime | Hold the result until its checked copy completes and release owned references on ordinary errors. A WebAssembly trap requires discarding the world. The direct process used about 1.82 MB more physical memory in this sample. Compression and peak usage were unmeasured. Final physical footprint and RSS were 113,410,648 and 129,073,152 bytes, then 115,229,272 and 130,777,088 bytes. |
| Determinism and branch isolation | Branching | A fork returned the original counter value after its parent advanced, and rewind restored the same counter. No host pointer is stored with the snapshot. |
| Security and escape surface | Input and result bounds | Reject oversized input, bad handlers, non-byte replies and insufficient output capacity. The host does not retain a memory slice while CPython can grow the heap. Trap safety follows the existing runtime. |
| Cross platform parity | Portability | Tested native macOS arm64 with the pinned wasm32 guest. Other systems and 64-bit guest pointer layouts were not tested. |
| Compiler tier compatibility | Compiler coverage | Ran the release Cranelift engine on the repository Python digest. Other engine configurations are untested. |
| Api and abi stability | Interface | A new method on the benchmark host leaves the existing text path intact. It copies into Python bytes and reads the result through the memory view. The public Wasmer SDK is unchanged. |
| Hot path latency impact | Call cost | The sample reverses 512 arbitrary bytes. Text includes hexadecimal encoding and decoding. The measurement excludes environment stepping. Warm p50 / p95 / p99 were 42,209 / 51,375 / 119,833 ns, then 1,417 / 1,500 / 1,625 ns. Throughput was 22368.16 and 692520.78 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Verified the actual Python guest, errors, byte limits, a fork and rewind.
- The new Rust source files are formatted.
- Lint passed for both Python files.
- Text and direct outputs matched the independent byte oracle.

The direct path still copies the input and result and does not roll back arbitrary Python side effects. This measurement covers opaque bytes and excludes full simulation steps. Discard the world on a WebAssembly trap.
