# CHK-18 · A checkpoint barrier for cooperating environments

Four compiled Wasm guests restored their linear memory, hidden mutable globals, host counters and queued UDP inputs across two branches. Separately, five WLK trials per mode verified 10,245 restores of an eight-kernel ring against independently calculated memory markers and messages.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | All replacements are allocated before any live queue or state changes. Only the original group can use the image. Network charges exclude the guest buffers. The embedder owns the guest quota. | The WLK trials held eight guest buffers. Median physical footprint and RSS were 7,733,656 and 12,894,208 bytes when sending again, 7,717,272 and 12,877,824 when restoring queued traffic. The network charge was 6,536 bytes. |
| Determinism and branch isolation | A writer excludes all participating steps. Prepared state replaces the live state before switch notifications. Fork implementations must isolate writable data. | Two saved states alternated for 2,000 restores. Refusal by each possible member left all live states intact. Four compiled Wasm worlds reproduced both branches using WorldSlot::fork_cow. |
| Security and escape surface | An opaque identity restricts restoration to the original group. No new guest-facing import or host permission. The caller is responsible for including all mutable state and using the admission gate for external work. | Foreign groups, a poisoned member, simultaneous steps, nested entry, a stale switch and a one-byte network budget were rejected. |
| Cross platform parity | Standard Rust locks and typed errors keep the API portable. Only test measurements use Darwin counters. | Six barrier tests passed on macOS arm64 and Linux x86-64. The crate also checked for wasm32-unknown-unknown. The compiled-world test ran on macOS. Linux arm64 was not run. |
| Compiler tier compatibility | The engine integration runs in the OmniWorld test suite, keeping execution-engine imports out of WLK. | The engine-free boundary check passed for 22 packages. The configured Wasmer engine compiled and ran a guest program. No cross-tier performance claim. |
| Api and abi stability | Replaced an empty Rust crate with an opt-in host API. Switch::restore still delegates to the same restore path. No ABI or CLI changes. | Kernel tests, switch tests and strict Rust documentation builds passed. The benchmark consumes local WLK crates as dev dependencies. |
| Hot path latency impact | Normal guest execution outside Fleet does not enter the barrier. The comparison restores an earlier state and resends versus restoring after all sends. The workload includes reading every payload and marker. | The earlier state measured 34,125 ns median and 75,625 ns p99 per ring. Restoring the in-flight state measured 24,458 ns median and 72,792 ns p99. The latter took 75,166 ns median to capture. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- All six group, fault and contention checks passed on macOS.
- All 22 switch cases passed.
- All six barrier tests passed in the isolated Linux guest.
- Five kernel tests passed including the eight-member ring. Five performance drivers were opt-in.
- Actual compiled Wasm guests replayed 16 branch cycles after mounting real copy-on-write slots.
- 10,245 verified eight-machine steps per mode, matching all 16 network payloads and eight memory markers per step.
- The coordinator compiled for WebAssembly.
- Kernel and all test targets checked on nightly.
- Checkpoint and switch lint passed.
- Kernel lint passed.
- The Wasmer integration test passed lint.
- Public API docs built with warnings denied.

This is a cooperative, process-local barrier for a fixed group. The host must route every step and callback through the group and supply the reversible state. No automatic recovery of unregistered resources, in-progress host operations or arbitrary operating-system processes is implied. The compiled-world fixture checks correctness only.
