# DET-11 · Host callback recording without repeat calls

Five fresh processes replayed 81,925 results from five matching tapes. Every reply matched the independent calculation. The live processes invoked the local tool 81,925 times. Playback invoked it zero times.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Playback holds the tape and a decoded index. Cloned branches share immutable events. | Live recording used 3,867,008 bytes of physical footprint and 5,472,256 RSS. Replay used 10,060,184 and 11,583,488 bytes respectively. Both decoding ceilings apply. |
| Determinism and branch isolation | Matching includes task, callback name and digest of the request. Starts and completions follow recorded order, independent of unrelated events. | Identical requests with different results, out-of-order finishes, nested steps and cancellation all passed. Divergence left the cursor unchanged. |
| Security and escape surface | Only live mode takes a provider closure. The caller controls admission and which outputs may be stored. Request hashing is not encryption. | Tests verified no invocation when even a minimal reply cannot fit. An unrecordable result after invocation is returned with a distinct error to prevent accidental retries. |
| Cross platform parity | The portable code uses the existing pinned codec and SHA-256. The benchmark alone uses Darwin accounting. | Eleven tests passed on macOS arm64 and x86-64 Linux. Linux arm64 was not run. |
| Compiler tier compatibility | No new execution-engine dependency, compiler hooks or code generation. | All 22 WLK workspace members passed the boundary check. |
| Api and abi stability | New callback variants follow the original wire tags. The public recorder API gains callbacks. No guest ABI or default permissions changed. | The earlier DET-05 pipe tape reproduced the same byte digest. All 31 syscall tests and 3 trace tests passed. |
| Hot path latency impact | A local SHA-256 tool is a small measured workload. There is no external network latency in the comparison. | Live capture measured 125 ns median and 250 ns p99. Replay measured 42 ns and 84 ns with a 1.65 ms median file load and indexing cost. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 45 tests passed on macOS across recorder, trace and syscall crates.
- 11 recorder tests passed on Linux.
- Five capture and replay pairs reproduced every result with no live callback on replay.
- The five DET-05 recordings retained their original SHA-256 digest.
- Nightly checked both crates including all tests.
- Recorder lint passed.
- Kernel benchmark lint passed.
- Public API documentation built with warnings denied.

These checks cover an opt-in Rust API with caller-authorized callbacks and an exact host-event subsequence. Language adapters, remote model providers, credential policies and whole-machine replay are separate work.
