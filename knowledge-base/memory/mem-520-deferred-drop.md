# RT-01j · Releasing the deferred callback owner

A deferred callback may exchange its registered handle for a direct one. Drop the actual owner left by the callback after preparing the outcome. Keep automatic cleanup on early returns and unwind. A pending continuation still needs its own handle. A swapped-out clone can keep the original environment alive after function reclamation.

With RT-01h, 10,000 ready deferred imports under call took 58.62 µs, down 16.21% from 69.95 µs on RT-01h alone and 31.98% from 86.18 µs on main. The call_async case improved 13.98% against RT-01h. No control regressed conclusively against RT-01h. Against main, sync_import/call_async regressed 1.05%. Alpha 5 won all six rows, taking 46.41 µs on the primary case, which leaves this branch 26.30% slower.

The measured macOS arm64 build passed 171 distinct release tests. The following cases cover this change.

- `a_deferred_callback_can_swap_its_environment`

See the [two-order experiment](../../records/RT-01j/02-experiment-and-benchmark.json) and [limitations](../../records/RT-01j/03-blast-radius.md). The result applies to the local branch `feat/rt-01j-deferred-drop` at `629659b9a3`. Linux remains untested.
