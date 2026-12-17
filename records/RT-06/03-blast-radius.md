# RT-06 · Carry a monotonic deadline through worker admission

World::call_until uses the earlier of the request cutoff and the program's existing guest timeout. Elapsed work and a busy budget are refused before charging. The worker discards late checkpoints and wakes its timer when an earlier check is needed.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | Each timed executor keeps one timer thread and the existing Store. Deadlines do not spawn per-call threads. A late result can build a temporary checkpoint which is dropped before publication. Final physical footprint and RSS were 3,998,176 and 13,746,176 bytes, then 4,063,688 and 13,811,712 bytes. |
| Determinism and branch isolation | Isolation | An expired or interrupted call cannot replace the last committed image. The timer submits an interrupt under its lock and disarms before the next Store entry. Tests read back hidden and linear state and reuse the executor. |
| Security and escape surface | Security | The host supplies the deadline. A caller cannot extend the program timeout, bypass instruction metering or refund credit after interruption. Pre-admission failure is free. |
| Cross platform parity | Platform | macOS arm64 ran the full release suite. An emulated Linux x86_64 guest checked interruption, scheduling and admission. Linux arm64 timing and functionality are unverified. |
| Compiler tier compatibility | Compiler | Programs must enable the existing native Cranelift poll path at compile time. The timer can interrupt a polling guest. It cannot guarantee a precise host return time or preempt every straight-line instruction. |
| Api and abi stability | Compatibility | The fixed timeout and ordinary calls remain available. A caller requesting an explicit deadline must use a timed program. A busy shared budget returns the existing WouldBlock I/O error. Checkpoint identity and guest imports are unchanged. |
| Hot path latency impact | Call latency | The first design compared with the previous request and added 1.83 microseconds at the median. Tracking the worker's scheduled check removed that observed penalty. Fixed and variable p99 ranges overlapped. The final p99.99 estimate rose from 64.22 to 96.06 microseconds. These times include state publication on successful calls. They do not establish a hard bound. Warm p50 / p95 / p99 were 6,583 / 10,208 / 13,500 ns, then 6,417 / 10,000 / 12,875 ns. Throughput was 139807.75 and 142116.73 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Seven unit tests, 30 integration tests and two doctests passed. Three measurements are opt-in.
- Build check passed.
- No Clippy diagnostics in this crate.
- Both deadline integration tests passed under emulation.
- Seven Linux unit tests passed.
- Rustfmt passed.
- Ruff passed.
- Formatting passed.
- 30,000 warm calls and three cold calls per policy with zero mismatches.

Host scheduling and checkpoint capture can delay return. A monotonic Instant is local to one process clock domain. Timed execution requires native Unix polls.
