# RT-01j · Release the environment after a typed deferred call

## Scope

Unified main is `2cff8de2`. This project has no production branch. [PR 5](https://github.com/ayushozha/unified/pull/5) added tracked slot lifetimes. Unified PRs, local branches and Linear show no merged equivalent to this release change. RUN-1152 covers broader host call costs. This branch depends only on RT-01h (`3a8b404d`). The bounded poll of RT-01i is independent.

On a disposable build, 10,000 ready deferred imports took 58.62 µs after an explicit release, versus 69.95 µs on RT-01h and 46.41 µs on alpha 5. The suspendable entry also improved by 13.98% against RT-01h. The remaining gap and a slower synchronous control against main preclude a general performance claim.

## Source and design

Paths are relative to `vendor/wasmer-engine/lib`.

- `engine/src/backend/sys/entities/function/mod.rs:1046–1139`, `call_typed_deferred`, constructs an owned handle. It invokes the host under the active store and then converts ready results or transfers a pending future. The compiler emits a separate aggregate drop call in the measured arm64 RT-01h build. Alpha 5 (`073cda17`) uses a lighter direct handle at lines 1043–1136.
- `engine/src/entities/function/async_host.rs:60–81,102–117,239–248`, `AsyncOwner`, `AsyncEnv::clone` and `AsyncEnv::registered`, distinguish a shared registration from a direct handle. The callback receives a mutable reference and can swap the two. Dropping a presumed original owner would be incorrect.
- Consume the actual remaining owner in a private native method after the outcome exists. Match both variants, just as the clone and store-access paths already do. Preserve automatic cleanup if conversion unwinds. Keep the original store scope and the separate owned pending future.
- RT-01b (`6f271da9`) changed ownership and borrowing across multiple paths. This change only exposes the release to the optimizer. It removes no store or lifetime checks. Generated code can differ across compilers and platforms.

## Checks

Compare each changed file against the isolated `deferdrop` snapshot. Exercise a host swap, reclamation while an escaped clone survives and final release. Include existing ready, pending, error, cancellation, allocation and wrong-store cases. Check Linux and other compiler tiers before promotion.
