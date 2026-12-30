# RT-01h · Typed async registration lifetime

A typed async registration holds one tracked environment. The callback and escaped handles share it on the owner thread. A pending call or retained clone can outlive the function. Keep the host registration and its matching cast in sync. Preserve the thread restriction, store identity check and exclusive access during a poll.

Sharing the registered environment reduced time for 10,000 ready async imports from 163.54 to 148.33 µs (9.30%). Ready deferred imports fell from 86.18 to 69.95 µs (18.82%). Both entry modes improved for async and deferred imports. Neither synchronous control moved conclusively. Alpha 5 still won all six rows, including 125.14 and 46.41 µs on the two synchronous entries.

The measured macOS arm64 build passed 170 distinct release tests. The following cases cover this change.

- `an_escaped_async_handle_outlives_its_registration`

See the [two-order experiment](../../records/RT-01h/02-experiment-and-benchmark.json) and [limitations](../../records/RT-01h/03-blast-radius.md). The result applies to the local branch `feat/rt-01h-typed-async-owner` at `3a8b404db2`. Linux remains untested.
