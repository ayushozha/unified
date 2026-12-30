# RT-01c · Poll synchronous entries without storing a future

## Baseline

Personal main 81d8d915 contains the native async activation code. The only matching merged PRs are 5, 6 and 7, with no related reviews or issue comments. No matching Linear issue appeared for call_typed_async with FutureBlock. There is no separate production branch. The unmerged RT-01b at 6f271da shares the tracked environment. On the pinned alpha 4 async_import benchmark, batches of 10,000 synchronous entries into a ready async import still took 155.49 µs on Unified against 135.82 µs on the other runtime across two process orders. Suspendable entries took 161.54 versus 135.74 µs. This work targets the synchronous entry.

## Existing architecture

In lib/engine/src/backend/sys/entities/function/mod.rs, call_typed_async determines suspendability on the Wasm stack. It always clones an Rc of the function, puts the future in a reusable heap block and passes it to wait_for_host_future. In src/backend/sys/async_runtime.rs only a pending suspendable call can transfer that block to the caller. The other branch polls once with Waker::noop and refuses Pending. The SDK already uses stack pinning for single-owner local futures. The upstream benchmark's poll_once helper is another example of std::pin::pin!.

## Scope and risks

Borrow the typed function to create and pin a local future when the call cannot suspend. Keep the publication of the active store valid throughout polling and the destructor, including during unwind. Keep the shared owner for environment handles that can escape. A suspendable call still needs a stable address if it yields. Do not move an already polled future, presume it is ready, re-execute a callback, skip its destructor or omit store checks.

Use a test that inspects retained storage and verifies state updates. Run the existing pending, nested, cancellation, interrupt and shutdown cases, plus the release VM suite with the ownership repairs. Compare original import batches in both orders and check suspendable and deferred cases independently. Watch for stack growth with large futures and keep the heap path where necessary.

Tokio 1.54.2 in this lockfile uses a compile-time threshold for boxing future state in src/runtime/mod.rs. Use its smaller 2 KiB threshold on both debug and release builds to keep nested imports small. Larger or suspendable futures stay on the original path.
