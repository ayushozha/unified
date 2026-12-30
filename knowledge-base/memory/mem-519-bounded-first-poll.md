# RT-01i · First poll on a synchronous entry

A small async wrapper can borrow its callback for a single synchronous poll. A pending result must trap and drop the future inside the poll scope. Measure the complete wrapper before constructing it. The 2 KiB bound applies to the wrapper alone. Keep stable heap storage for larger and suspendable calls. Reclamation is forbidden during active calls.

With RT-01h, 10,000 ready async imports under call took 96.95 µs, down 34.64% from 148.33 µs on RT-01h alone, 40.72% from 163.54 µs on main and 22.53% from 125.14 µs on alpha 5. Against RT-01h, async_import/call_async regressed 1.74% and sync_import/call regressed 1.22%. Against main, sync_import/call_async regressed 0.86%. Alpha 5 still won the other five rows.

The measured macOS arm64 build passed 174 distinct release tests. The following cases cover this change.

- `a_sync_first_poll_keeps_its_store_in_reach_during_drop`
- `a_synchronous_first_poll_can_reenter_its_own_registration`
- `backend::sys::entities::function::first_poll_tests::large_futures_keep_the_existing_heap_block`
- `backend::sys::entities::function::first_poll_tests::synchronous_entries_leave_no_retained_future_storage`

See the [two-order experiment](../../records/RT-01i/02-experiment-and-benchmark.json) and [limitations](../../records/RT-01i/03-blast-radius.md). The result applies to the local branch `feat/rt-01i-bounded-first-poll` at `fc170d6095`. Linux remains untested.
