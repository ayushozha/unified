# CHK-17a · Rewind virtual machine socket queues

All 1,024 kernel instances received their original stream bytes and datagrams on each of two restores. Five independent two-kernel trials per mode delivered identical bytes across 40,965 steps per mode.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Weak identities keep the image from holding ports open. The explicit budget includes held bytes, datagram charges and both directions of each stream once. Fixed metadata is additional. | A one-byte deficit failed before export. Dropping 1,024 kernels released the listeners before dropping the image. Median physical footprint rose from 3,260,800 to 3,359,104 bytes. RSS rose from 8,224,768 to 8,323,072 bytes. |
| Determinism and branch isolation | Queue copies include urgent marks, pending sends, FIN, error quotes, addresses and byte accounting. Callers must pause every participating machine and timer. | Verified both directions, truncation, empty datagrams, reusing two snapshots, and different flushes of a single pending datagram. Checked SHA-256 against an independent reference. |
| Security and escape surface | No external handles are deserialized. Matching uses object identities and retained weak references. A missing peer, a pending handshake or a changed binding invalidates the operation. | Foreign and duplicate namespace lists, a missing peer and reuse of an address by another socket all failed. An earlier socket kept its post-checkpoint data on rejection. |
| Cross platform parity | Portable Rust. Darwin process accounting is test-only. | 18 switch tests passed on macOS arm64 and Linux x86-64. The two network crates compiled for wasm32-unknown-unknown. Linux arm64 was not run. |
| Compiler tier compatibility | The WLK crates remain engine-free. These operations copy socket state only. | All 22 workspace packages passed the boundary check. |
| Api and abi stability | Additive Rust API without changes to WASIX imports or C functions. Timer notification runs outside socket locks and only after queue writes finish. | 254 network tests, 18 switch tests and three focused kernel tests passed. Public docs built with two existing private-link warnings. |
| Hot path latency impact | Ordinary reads and writes do not perform snapshots. Rewinding two kernels instead of sending the same payload again reduced the median but increased the measured tail. | Fresh send and receive measured 2,042 ns median and 2,792 ns p99. Restore and receive measured 1,667 ns median and 2,917 ns p99. One-time capture measured 7,834 ns median. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 254 network tests passed.
- 18 switch tests passed including all five new namespace cases.
- 18 switch cases passed in the isolated Linux guest.
- Three kernel regressions passed. One exercised 1,024 kernels during two restores. Three opt-in benchmarks were skipped by this command.
- 40,965 verified steps in each mode, five sequential trials each, matching payloads.
- The WebAssembly cross-check succeeded.
- Nightly checked the kernel including tests.
- Network and switch lint passed.
- Kernel lint passed.
- Documentation built. A separate warnings-as-errors run failed on two existing links to private modules in icmp.rs and ports.rs.

This step covers local namespace queues in a paused, unchanged network. It does not recreate sockets, rewind wall-clock timer deadlines, serialize host transports, capture direct backend queues or impose a machine barrier. Switch-level capture is the next part of CHK-17.
