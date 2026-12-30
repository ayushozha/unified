# RT-01n · Call buffer for ordinary native entry

## Existing behavior and comparison

Unified main and origin/main both point to `2cff8de2`. This personal repository has no separate production or integration branch. This local experiment starts at `bd7efd9a`, whose vendored sources match the RT-01l benchmark revision `25934d6a`. It excludes RT-01m. No equivalent buffer change appeared in the 15 Unified PRs, the local branches, the engine index or the RT-01 records. [RUN-1152](https://linear.app/wasmer/issue/RUN-1152) discusses host call overhead. [RUN-1189](https://linear.app/wasmer/issue/RUN-1189) and [RUN-924](https://linear.app/wasmer/issue/RUN-924) reinforce full byte initialization and valid empty slices.

In four `dynamiccheck` passes, ordinary addition on RT-01l took 41.73 ns versus 41.26 ns on Wasmer Engine 8 alpha 5, an inconclusive difference. The empty call took 18.41 ns versus 17.26 ns, a clear loss. RT-01m changed the result type copy and made addition 11.92% slower when added to RT-01l. Keep the original result type collection. This new trial has no measurements yet.

## Source evidence and design

Paths are relative to `vendor/wasmer-engine`.

- In `lib/engine/src/backend/sys/entities/function/mod.rs`, `Function::call_wasm` builds an eight-slot inline SmallVec for the larger of the parameter and result counts. SmallVec 1.16.6 uses `from_elem` to initialize the requested elements in a temporary vector. The arm64 `dynamic/call_paths` executable then copies 144 bytes between stack locations at `0x100007e30–0x100007e54`, even at zero length. The same move is present in `dynamic/static_and_dynamic_functions` and alpha 5 (`073cda17`).
- Both `call_wasm_raw` and `results_from_raw` already accept slices. Following the local temporary storage pattern in `Function::new_with_env`, borrow the prefix of a fixed local array for a short call. For a wider call allocate a vector with the exact logical length. Share the existing capacity as a named constant. `lib/types/src/value.rs` implements `RawValue::default` by zeroing all 16 bytes.
- Keep a distinct buffer per invocation. Thread-local reuse would complicate nested calls. Uninitialized storage would violate the value contract. No special cases for a particular signature or guest.

## Impact and checks

This affects synchronous native `Function::call` and `call_wrapped`. Leave argument validation, store handles, result metadata ownership, wrapper argument restoration, interrupt registration, typed calls, raw entry and asynchronous storage unchanged. Full-array initialization can cost time for short calls. Check code generation, memory and the 20-argument control.

Check empty, one, eight and nine values, both unequal directions, repeated entry, type errors, a guest trap, a nested call and retry. Compare all 22 existing cases against RT-01l and alpha 5, using addition as the primary case. Keep the typed addition control under review. Treat changes in unrelated paths as possible code placement effects. Retain independent rollback and keep approval closed.
