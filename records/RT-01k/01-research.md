# RT-01k · One less future for typed imports

## Baseline and scope

Unified main and origin/main both point to `2cff8de2`. There is no production branch. Searches of Unified PRs, local branches, the knowledge base and Linear found earlier ownership and synchronous first-poll work but no equivalent change for a suspending typed import. [PR 5](https://github.com/ayushozha/unified/pull/5) added tracked lifetimes. RUN-1152 covers host-call costs more broadly.

This local candidate starts at RT-01i (`8044a2e6`) with the RT-01h owner. RT-01b changed environment access, and RT-01c and RT-01i addressed the first synchronous poll. The separate RT-01j deferred path does not change here.

In two process orders, the combined comparison build `jointfix` took 148.09 µs for 10,000 ready async imports through `call_async`, versus 124.71 µs for Wasmer Engine 8 alpha 5 and 162.14 µs for main. That leaves 2.34 ns per import to close. Explicitly finishing the environment took 152.37 µs, and combining that with an inline hint took 160.92 µs. Neither change is included. These are baseline observations. This candidate still needs its own measurement.

## Research and design

Paths are relative to `vendor/wasmer-engine/lib/engine`.

- `src/backend/sys/entities/function/mod.rs:909–959` on main and lines 906–956 on alpha 5 (`073cda17`) put a wrapper around `func.invoke(...).await` in a reusable heap block. RT-01i keeps that path at lines 963–970 for large wrappers and entries that can suspend.
- `src/entities/function/async_host.rs:358–384`, `AsyncHostFunction::invoke`, creates another async block to await the actual host and convert its result. The compiled arm64 poll in `jointfix` at `0x10001144c` contains state bytes at offsets 0x5d, 0x24 and 0x1c. The alpha 5 poll at `0x10001031c` has the same nesting. The amount of time this costs is unknown.
- `src/backend/sys/entities/function/mod.rs:1711–1747`, `AsyncHostTrampolines::function_callback` for `ReturnsFuture`, already knows the callback and result types. Pass a constructor for one owned future as the existing deferred trampoline passes a typed callback. Await the host inside that future and reuse `typed_results` at lines 1044–1053 for the same error conversion. Keep the public trait, deferred calls, dynamic calls and the small synchronous poll unchanged.
- `src/backend/sys/async_runtime.rs:620–671,711–807`, `wait_for_host_future` and `FutureBlock::place`, keep the address stable across suspension. Keep both owners inside the future and the current poll scope around invocation and destruction. Moving a pinned future or borrowing the callback across suspension would jeopardize lifetime guarantees.

## Impact and checks

The new constructor runs before the first poll. Only its async body may execute host code. Keep the synchronous size bound, trap, interruption, pending handoff, cancellation, store identity and raw result checks. The heap path also handles large synchronous futures. No new state, allocations, unsafe operations or public types are needed.

Extend `tests/async_contract.rs` with a typed host error before and after waiting and a check for cancellation. Keep coverage of multiple argument and return types, large wrappers, interrupts, nested calls, owner-thread checks, allocation counts, wrong-store values and release after cancellation. The primary case is `async_import/cranelift/async_import/call_async`. Compare unchanged and modified builds in both orders and report all five controls. Cross-platform execution remains unverified.
