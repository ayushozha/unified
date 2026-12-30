# RT-01e · Synchronous callback ownership

A synchronous native callback borrows the environment while its registration stays live. A handle escaping through as_ref still needs a tracked lease. The host callback can call itself again through a guest. Dynamic callbacks share their boxed registration on both routes. Only the currently active call receives the store. A shorter reborrow stays local, while a consumed handle and an async handoff keep their own leases.

A typed callback reading host state fell from 9.731 to 7.270 ns on the native stack and from 7.571 to 5.171 ns on the Wasm stack. Three other call paths regressed in both orders against main. Function add took 1.17% longer, typed calls without arguments took 1.13% longer and the basic static function took 2.10% longer. The native callback with host state still took 24.39% longer than alpha 5.

The macOS arm64 build passed 87 release tests. Three cases cover this change.

- `a_handle_taken_from_a_callback_keeps_the_environment_alive`
- `backend::sys::entities::function::env::tests::synchronous_views_and_reborrows_borrow_the_owner`
- `recursive_callbacks_keep_their_environment_through_an_error_and_retry`

See the [two-order experiment](../../records/RT-01e/02-experiment-and-benchmark.json) and [limitations](../../records/RT-01e/03-blast-radius.md). The result applies to the local branch `feat/rt-01e-sync-host` at `7518b2b424`. Linux remains untested.
