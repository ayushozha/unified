# RT-01h · Share the tracked owner of a typed async callback

## Baseline and prior work

Unified main and origin/main both point to `2cff8de2`. This independent project has no production branch. [PR 5](https://github.com/ayushozha/unified/pull/5) added slot generations and tracked ownership. The search of Unified PRs and Linear found no parallel change for typed async ownership. RUN-1152 covers the wider cost of host calls. The existing RT-01 validation covers other workloads.

The local RT-01b experiment at `6f271da9` changed dynamic imports, all async handles and borrowing during a poll. It also depended on the synchronous borrowing branch. This experiment isolates ownership of native typed registrations on current main. Direct handles still own their original environment. An explicit store access still takes the same individual lease. This leaves the dynamic path, other backends and the sync branch independent.

The December 29 first pass over 10,000 imports took about 162 µs for async and 85.5 µs for ready deferred calls on main. Adding the diagnostic on top of RT-01e gave about 148 and 70.7 µs. Alpha 5 took about 123 and 46.2 µs. These are preliminary measurements of a combined build. The independent branch needs its own checks.

## Source and design

Paths are relative to `vendor/wasmer-engine/lib`.

- `engine/src/backend/sys/entities/function/mod.rs:351–399,909–959,1046–1139` registers a boxed typed async callback. Both `call_typed_async` and `call_typed_deferred` clone a full environment before the body can use it. Alpha 5 has the same structure with lighter handles.
- `vm/src/store.rs:221–224,2873–2897` tests for live owners. A clone and drop update the external count and the Arc count even for a body that ignores its environment. The owner must survive a pending call or a clone kept by host code.
- `engine/src/entities/function/async_host.rs:50–88,202–213` retains a store ID and uses a poll slice to grant access. Keep the direct variant for handles constructed outside typed imports. Share one registered FunctionEnv through Rc for typed callbacks, just as `AsyncHost` already shares its function at `function/mod.rs:1345–1348`. Each call receives a separate AsyncEnv.
- `engine/src/entities/store/async_.rs:493–509,590–594` states the owner-thread rule. `store/inner.rs:13–22` embeds a thread-local Weak in every async store. The registration lives in a store-owned `Box<dyn Any>` at `vm/src/export.rs:34–47`. A handle dropped elsewhere can enqueue reclamation only. The store releases the registration. Retain the explicit non-Send marker.
- `engine/src/backend/sys/entities/function/mod.rs:1341–1423,1654–1772` stores the stack flag offset measured on the concrete box. The shared raw trampoline forwards the opaque context without reading it. Both typed callback signatures must agree with the registration. Async bodies use AsyncHost<F>, deferred bodies use F. Synchronous wrappers still take StaticFunction. Dynamic contexts and the VM calling convention stay unchanged.

## Risks and checks

A borrowed handle could dangle after suspension. A second store must never reach that state. Keep the existing poll guard, generation checks and pending-future storage. Exercise an escaped clone after dropping the registration, cross-store refusal, cancellation, successful resumption, nested cleanup and final reclamation. Verify the owner-thread constraint at compile time. Recheck typed and deferred paths against main and alpha 5 in both orders. Report the added per-registration allocation, time to create registrations and remaining call overhead where measured. No tests have run on this branch yet.
