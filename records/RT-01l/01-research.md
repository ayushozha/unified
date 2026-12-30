# RT-01l · Small argument lists for native dynamic imports

## Scope and evidence

Unified main and origin/main are both `2cff8de2`. This private project has no production branch. The local branch starts from RT-01e (`01731d1c`), which already lets synchronous callbacks borrow their environment and re-enter the same registration. It does not require RT-01k. Unified PRs, local history, the knowledge base and Linear show no equivalent change. [PR 5](https://github.com/ayushozha/unified/pull/5) introduced tracked handles. RUN-1152 covers guest and host call overhead.

Both orders of `typedcheck` showed a deficit. Dynamic calls took 29.673 ns on the combined parent and 27.575 ns on Wasmer Engine 8 alpha 5. With a host environment they took 30.462 and 28.600 ns. These measurements apply to the existing builds. This trial has no timing yet.

## Source and alternatives

Paths are relative to `vendor/wasmer-engine`.

- `benches/call_paths.rs:103–125` uses the same one-argument signature for both dynamic calls. In `lib/engine/src/backend/sys/entities/function/mod.rs:79–117`, `Function::new_with_env` always builds a SmallVec with room for eight Values. Alpha 5 (`073cda17`) uses the same source pattern. RT-01e still constructs the argument buffer.
- In the arm64 `jointfinal` benchmark, the host wrapper at `0x10002f5e0` reserves 576 bytes and calls `Value::from_raw` at `0x10002f684` and the SmallVec destructor at `0x10002f7a4`. In alpha 5 the corresponding wrapper at `0x10002cf80` reserves 464 bytes. Numeric input conversion is inline and the argument buffer needs no drop call on that path. The existing SmallVec does not allocate on the heap for a single argument.
- `lib/engine/src/entities/value.rs:159–244`, `Value::from_raw`, recovers owned handles for references. Keep that conversion for every input. Each callback must own its inputs until it returns. A shared scratch buffer would require special handling for nested use. Skipping reference checks or changing the representation of Value would extend the scope.
- Match the argument slice, as the JS backend already does in `lib/engine/src/backend/js/jspi.rs:281`. Pass an empty slice for no arguments and a local array for one, independent of type. Preserve the existing SmallVec for multiple arguments. Keep the same decoder, store borrow, callback, result validation, interrupt and trap paths. Async and deferred registrations use separate code and retain their existing owned state for cancellation and suspension.

## Checks and trade-offs

A new branch on the argument count may slow wider signatures or increase stack usage. The tracked Value destructor still runs. Compare both dynamic callback rows and the other call controls in opposite orders. Do not infer a speedup for all arities from one-input timings.

Exercise zero, one, multiple and spilled arguments, nested reference calls, errors and reuse. Verify that the outer input remains live through a nested call and all handles release afterward. Include existing wrong-result, foreign-store, callback panic, async, interrupt and allocation checks. Linux and compiler tiers require independent evidence.
