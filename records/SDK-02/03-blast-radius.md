# SDK-02 · Native Rust API for independent WebAssembly worlds

A Wasmer program now creates independent worlds, calls numeric exports and manages opaque snapshots. Eight external tests and the guide example passed in debug and release. Compiling once removed repeated startup work for this small guest.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Immutable shared images contain guest memory and mutable globals. A thread owns at most one warm store. An idle peer can retain its last store until replacement or thread exit. | One worker alternated two programs and retained a readable checkpoint beyond world drop. Median final physical footprint and RSS were 7,700,984 and 17,203,200 bytes, then 4,178,400 and 13,680,640 bytes. |
| Determinism and branch isolation | Every call mounts the committed image and only publishes a new checkpoint on success. | Four workers ran 128 independent calls. Growth, traps, cross-thread restore, limits and private globals passed. |
| Security and escape surface | No host imports. Reject unsupported state and meter each guest call. The instruction budget does not cover compilation. | Endless loops exhausted fuel. Trapping writes did not commit, and a foreign image was rejected. |
| Cross platform parity | This uses the native engine and its existing copy-on-write support. | macOS arm64 ran the tests. No Linux x86-64 or arm64 SDK run is claimed. |
| Compiler tier compatibility | The compiler uses a new metering middleware instance per module. | Cranelift was exercised with real WAT. This SDK does not advertise other compiler tiers. |
| Api and abi stability | A new local crate leaves package-based Sandbox and its CLI consumer unchanged. | Rustdoc passed with warnings denied and the README example ran in both profiles. |
| Hot path latency impact | Compare compile and call on each iteration with a single initial compile and one fresh world per call. The latter paid a median 3.88 ms initial compilation cost. | All runs returned the same digest. Warm p50 / p95 / p99 were 1,889,166 / 4,160,042 / 7,195,958 ns, then 6,708 / 11,042 / 25,792 ns. Throughput was 437.04 and 117,108.86 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- All eight Rust integration cases passed.
- All eight release cases passed.
- The user guide ran against the release build.
- All targets compiled.
- The SDK passed Clippy with warnings denied.
- The Rust API documentation built with warnings denied.
- 2,570 independently created worlds matched the expected outputs, including mutable global and memory state.

This is a process-local native SDK for bounded modules with one private exported memory, numeric functions and no imports, start function, tables or passive segments. Package execution stays in the sibling native SDK. The measurements use a small guest.
