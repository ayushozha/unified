# DET-07 · Routing across 1,024 WLK kernels

Five independent 1,024-kernel runs delivered 81,920 warm TCP and UDP pairs. The received data matched a separately calculated SHA-256 in all ten runs including the two-peer baseline. A warm pair rose from 2.125 to 3.458 microseconds at the median. The switch and kernel production paths are unchanged.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Guest memory and descriptor tables are independent. The only new unsafe code reads a typed Darwin resource record in an opt-in test. | Live footprint was 257,983,088 bytes and RSS was 262,635,520 bytes. All listeners disappear and a released address can be claimed again. |
| Determinism and branch isolation | A tagged request and datagram wait on each link before the test drains in reverse. | The receiving kernel checks the TCP peer, UDP sender and payload, including empty datagrams. Ten runs matched the independently hashed input sequence. |
| Security and escape surface | Only a switch-backed network is supplied to the test host. No host socket backend, port or external resolver is opened. | The Linux guest had no external network interface. Duplicate addresses and bindings failed. |
| Cross platform parity | Portable regression tests run independently of Darwin memory sampling. | Both switch tests passed on arm64 macOS and in an x86-64 Linux VM. Linux arm64 was not run. The unrelated macOS mapping failures are recorded below. |
| Compiler tier compatibility | The fixture exercises WLK directly. It does not compile or execute Wasm through Cranelift, LLVM or Singlepass. | The dependency check found no engine dependency in 22 WLK packages. |
| Api and abi stability | Only test modules, development dependencies and benchmark tooling changed. | The locked workspace check passed. There is no production symbol, WASIX layout or C ABI change. |
| Hot path latency impact | Scaling the active working set reduced throughput from 417,988 to 237,091 verified pairs per second. | Warm p99 rose from 3.958 to 11.709 microseconds. This is an observed size comparison, with identical production code in both trials. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- The macOS kernel network suite passed 63 tests. The ignored benchmark ran separately.
- The network and switch crates passed 254 and 13 tests respectively.
- Both new kernel tests passed in the isolated x86-64 Linux guest.
- Ten independent benchmark processes passed payload, source, digest and listener checks.
- The nightly build check passed for all targets in the three crates on macOS.
- The pinned Clippy checks passed.
- All 22 workspace packages passed the engine boundary check.

The full macOS kernel run also exposed 12 shared-file mapping failures. The same 12 cases failed on clean 81d8d915. They are outside the network change and are being tracked separately. The benchmark uses one kernel task per machine, synthetic memory and sequential traffic. It does not claim guest Wasm throughput, parallel execution or a fully passing macOS workspace.
