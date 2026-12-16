# RT-06 · Honor the remaining time on a queued call

## What exists

Private main 81d8d91 has `vendor/wasmer-engine/lib/engine/src/entities/store/mod.rs::Store::interrupter`. It requests a trap at instrumented function entries and loop headers. It cannot interrupt every native instruction. The SDK branch already configures polling in `vendor/wasmer-next/lib/sdk/world/src/lib.rs::Program::with_config` for a program-wide timeout. `World::invoke` uses a sleeping timer in `src/deadline.rs::Watchdog::arm` and discards late guest writes. The timer assumes consecutive deadlines can only move later. A caller cannot carry an earlier cutoff through a queue or require checkpoint capture to finish on time. The RT chapter, crate index, tests, existing implementation and private PR and ticket searches show no per-request deadline API.

## Change

Follow the standard Rust monotonic Instant convention for deadlines and the existing store interruption mechanism. Use an optional earlier cutoff on a program compiled with host interrupts. Reject uninstrumented programs. Preserve the fixed upper limit. Check expiry before work, at admission and before publishing a new snapshot. A shared credit ledger can be locked for the length of another guest call. Reject contention without charging the timed caller. Preserve existing blocking behavior for ordinary calls.

When the previous call was cancelled the timer may still be asleep until its old deadline. Retain that timestamp and notify it if the next deadline is earlier. Continue using one timer per timed executor. Keep the timer lock through interrupt submission and disarm it before reusing the Store. Avoid changing the checkpoint format.

## Checks and costs

Test elapsed deadlines, a long call followed by a short cutoff, an attempt to extend the configured ceiling, busy shared credits, trap rollback and the next call after timing out. Compare matched real guest updates with fixed and alternating dynamic cutoffs, reporting latency through p99.99 and both memory readings. Check Linux under emulation where available. Host scheduling, a long straight-line operation and checkpoint creation can delay return. Never use timing alone to score a guest.
