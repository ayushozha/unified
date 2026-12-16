# PAR-05 · Bounded binary simulation results in guest memory

Route env_step through a checked binary action and a 145-byte reply. Store the last eight replies inside the interpreter so snapshots include history. Keep the scripted text entry point.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Bounded memory | Eight entries retain at most 1,160 bytes of record data plus Python object and deque overhead. Compression and peak use were unmeasured. Final physical footprint and RSS were 113,820,224 and 135,053,312 bytes, then 113,099,352 and 134,332,416 bytes. |
| Determinism and branch isolation | Snapshots | The parent, sibling and restored world agreed on saved observations and the open transaction. History follows reset and rewind, with no separate host cursor. |
| Security and escape surface | Validation | Input actions retain modulo semantics. Reject unknown bits, non-finite fields and truncated or oversized records. A failed lookup must leave the last successful reply valid. The host relies on the fixed trusted benchmark fixture. GuestCtx also exposes a mutable slice from shared input in the legacy kernel, a pre-existing aliasing risk that remains outside this patch. |
| Cross platform parity | Host | Tested macOS arm64 and wasm32. Little-endian decoding is explicit. Other host and guest architectures are untested. |
| Compiler tier compatibility | Compiler | Tested the release Cranelift engine with the pinned Python package. |
| Api and abi stability | Compatibility | The scripted _step entry point still prints the legacy result and clears binary history. env_step uses the new byte handler. Reads are synchronous and confined to one owner per Store. |
| Hot path latency impact | Step timing | Median latency fell by 69% on this trace. The 99th percentile increased by about 1%. The comparison includes Python and SQLite processing. It excludes setup, resets and hashing. Warm p50 / p95 / p99 were 32,625 / 269,792 / 424,875 ns, then 10,125 / 238,708 / 429,042 ns. Throughput was 10380.66 and 14148.43 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Compared 21 turns, terminal state, wraparound, reset, missing age, fork and rewind.
- Rejected invalid flags, lengths and out-of-domain numbers.
- The direct byte transport still passed.
- Fleet regression passed.
- Formatting passed for the new Rust module.
- Python lint passed.
- Compared every reply and final state digest.

The eight-entry history is local to each synchronous interpreter. It does not support concurrent readers of a single Store. The test measures dense OmniWorld records on one macOS arm64 host. Clippy fails on the pre-existing GuestCtx::mem_slice_mut(&self) in py_vm.rs (clippy::mut_from_ref). Track the shared access fix separately. Neither added module received a Clippy diagnostic.
