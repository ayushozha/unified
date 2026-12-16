# DET-05 · Bounded syscall and trajectory exports

A WLK layer now records register arguments, typed results and cancellations. The caller selects the application input, output and state change to include per step. Five processes each exported 81,925 events in 1,061,585 bytes with the same file digest. Every eight-byte pipe output matched the run without recording.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | The writer checks remaining bytes before copying a slice. Decoding borrows payloads and caps the count. Export takes a separate copy. | Tested exact budgets, short headers, oversize lengths, invalid digests and truncated inputs. Live footprint before export was 4,112,768 bytes versus 2,916,736 with recording off. |
| Determinism and branch isolation | Each recorder owns one log. A ticket links a completion to its entry even when a later call finishes first. No lock is held over dispatch. | Overlapping tasks, cancellation, restarts and immediate results pass. The decoded state in 81,925 events matched five times. |
| Security and escape surface | Syscalls never dereference extra guest pointers. Export is explicit and includes only scalar values and caller-selected payloads. The tape may contain confidential data. | An invalid descriptor still wins over an invalid address. A bit flip fails verification. The digest does not establish who created a tape. |
| Cross platform parity | The wire format uses explicit integers and the pinned workspace codec. Darwin memory accounting is test-only. | The seven recorder tests ran on macOS arm64 and x86-64 Linux. Native Linux arm64 has not run. |
| Compiler tier compatibility | The layer depends only on the syscall interface and existing encoding and hashing libraries. | The engine boundary script passed for all 22 WLK packages. No compiler backend is involved. |
| Api and abi stability | All new types belong to the previously empty wlk-record. The generated guest ABI and default stack are unchanged. | The existing 31 syscall and 3 trace tests passed. Rustdoc built with warnings denied. |
| Hot path latency impact | The optional recorder reduced throughput on this small pipe workload from 933,960 to 715,412 steps per second. | Warm p50 rose from 917 to 1,292 ns. Both p99 values were 1,833 ns. Median export took 508,834 ns, outside the per-step interval. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 41 tests passed across the recorder, tracing and syscall crates.
- Three kernel tests passed. Two benchmarks run separately.
- All seven recorder tests passed in the isolated Linux guest.
- All ten runs matched independent guest output hashes. The five recordings were byte-identical.
- The nightly check passed for all targets in the three crates.
- Clippy passed for the recorder, tracing and syscall crates.
- Kernel test code passed Clippy.
- The public recorder documentation built with warnings denied.

The opt-in layer records scalar syscall data and explicit state changes. It does not capture the guest heap, automatically authorize host lookups or replay arbitrary kernel side effects. The twelve pre-existing macOS shared-file mapping failures remain separate.
