# RL-12h · Connect training to a persistent incident worker

## Existing state

Private main 81d8d91 has a benchmark entry point in `benchmarks/omniworld/engine/src/main.rs::main` with no live ChronoLab control path. The local release tests can load unmodified Python, send tool bytes, rewind an entire linked world and score a frozen snapshot in a separate Store. The trusted controller currently exists only in test harnesses. The earlier private checkpoint PR concerns internal globals. The ticket search turned up no matching controller. The RT and RL chapters require explicit state boundaries, honest action accounting and a private grader. The existing `vendor/wasmer-next/lib/sdk/world/src/parity.rs::Program::verify_parity` reads bounded JSON lines with BufRead, while the Python SDK RPC code limits message sizes and distinguishes transport faults.

## Design

Expose a local stdin/stdout mode in the existing optimized binary. No listener or network access. Only the trusted controller can open a case, save or restore one of a bounded number of worlds or ask for a terminal grade. The policy can provide only the command string in a tool request. Keep every guest command a byte exchange. Load the existing fixture builder and private grading implementation for both tests and this mode. Retain a clean post-import snapshot to isolate successive cases. Save the current world and its completion status together. Opening a new case drops every saved handle. A guest trap or invalid grade terminates the process with an infrastructure error, never a fabricated task score.

Use a bounded controller client with a monotonic timeout and explicit cleanup for broken pipes or a stalled worker. Check real mixed turns, out-of-order restores, invalid slot requests, attempts to reuse a previous case, repeated scores and cleanup. Compare eight independent reconstructions of a suffix with restoring the same shared prefix. Count every action including replay. Include physical memory and resident memory across the live worker. No training result is implied by this transport check.
