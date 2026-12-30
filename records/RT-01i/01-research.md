# RT-01i · The first poll of a typed async import

## Scope

Unified main is `2cff8de2`. This project has no production branch. [PR 5](https://github.com/ayushozha/unified/pull/5) introduced tracked store ownership. Unified PRs, local branches and Linear show no merged equivalent. RUN-1152 covers the wider host call cost. This branch depends only on the private registration carrier and tests in RT-01h (`3a8b404d`). The deferred, synchronous and linker changes are independent.

A disposable build on RT-01h took 96.95 µs for 10,000 async imports from a synchronous guest entry. RT-01h alone took 148.33 µs and alpha 5 took 125.14 µs. This is a case where the host can finish immediately. The suspendable entry slowed by 1.74% relative to RT-01h. Keep that regression visible.

## Source and design

Paths are relative to `vendor/wasmer-engine/lib`.

- `engine/src/backend/sys/entities/function/mod.rs:909–962`, `call_typed_async`, clones the callable and places every wrapper in a reusable heap block. Alpha 5 (`073cda17`) uses the same pattern at lines 906–959. A synchronous entry must either finish or trap on its first poll.
- `engine/src/backend/sys/async_runtime.rs:603–660,689–714`, `wait_for_host_future` and `FutureBlock::place`, preserve the first address across suspension. Keep that path for every suspendable entry and for large wrappers. Only the existing synchronous poll with its no-op waker can be shared with the new path.
- `vm/src/store.rs:1279–1295`, `reclaim_pending_if_idle` and `reclaim_unused`, reject reclamation while an entry is active. A borrowed callable ends before that entry returns. A callback can re-enter or keep its own clone of the environment.
- The old RT-01c change at `8948fc96` constructed the host future before entering the poll scope. It bounded only the body. Use the size of the complete wrapper and borrow the callable inside an async block. Poll and destroy the pinned future under the original store even on pending, error or unwind. Keep the owned AsyncEnv and existing result and trap conversions.
- Tokio 1.54.2 `src/runtime/mod.rs::BOX_FUTURE_THRESHOLD` uses 2 KiB in debug and 16 KiB in release. Use the conservative 2 KiB bound in both profiles given nested calls. It bounds the wrapper alone.

## Checks

Compare every changed file to the frozen `readyborrow` snapshot from the bounded poll and borrowed callback patches. Check small and 4 KiB bodies, nested calls and reclamation, drop under the right store, the pending trap, errors and panic recovery. Record the unchanged suspendable paths as controls. Linux and non-Cranelift tiers remain unverified.
