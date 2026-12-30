# RT-01m · Copy synchronous result types from the existing slice

## Baseline

Private main and origin/main are `2cff8de2`, with no separate production branch. This change stands alone. RT-01l optimizes arguments passed from a guest to a host callback. This trial applies to a caller invoking a function through `Function::call` or `call_wrapped`.

In the completed paired comparison, the combined build and Wasmer Engine 8 alpha 5 took 17.97 and 16.94 ns for a no-op, 40.45 and 38.45 ns for addition. The separate two-input and twenty-input dynamic cases took 41.18 and 85.56 ns on the combined build, compared with 37.93 and 83.12 ns on alpha 5. These numbers precede the change.

## Existing code and alternatives

- In both main and alpha 5 (`073cda17`), `vendor/wasmer-engine/lib/engine/src/backend/sys/entities/function/mod.rs:461`, `Function::call_wasm` copies the result types with a generic iterator. At line 632, `call_raw` copies the same type slice with `InlineValues::<Type>::from_slice`. The pinned smallvec 1.16.6 implementation in `src/lib.rs:1995` supports Copy types, retaining inline storage through eight entries and moving larger copies onto the heap.
- The arm64 combined call_paths binary calls the general SmallVec extension routine from `0x100007fdc`. At `0x100022588` the empty and one-result paths take 45 and 52 instructions respectively, counting the return. Alpha 5 calls its extension routine from `0x100015090`. This is common work on both engines. Faster copying remains a hypothesis.
- A borrowed signature cannot cross the call. The call or a returned function reference can grow and move the store's function list. Keep an independent copy before entering any wrapper. The earlier direct-entry experiment reused a checked function pointer and slowed addition by 4.4% in both orders. This trial leaves every lookup and validation in place.
- I checked personal PRs, branch history, the store and realtime knowledge base, earlier measurement patches and [RUN-1152](https://linear.app/wasmer/issue/RUN-1152). [RUN-719](https://linear.app/wasmer/issue/RUN-719) covers multi-result interoperability. [PR 5](https://github.com/ayushozha/unified/pull/5) introduced tracked store slots. The existing `reference_types.rs` growth test checks three results, and `call_wrapper.rs` checks retries with one.

## Trial and limits

Use the same slice copy as `call_raw` for all result counts. No ABI, allocation threshold, argument or result conversion, async, interrupt or trap handling changes. Test zero, one, exactly eight and nine mixed results, intervening function creation and re-entry. Confirm the full release suite and compare both dynamic entry drivers with the same combined parent, main and alpha 5. Check wide returns separately before assuming any improvement beyond common signatures.
