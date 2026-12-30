# RT-01k · Typed async result conversion

On the native heap path, one future can hold both owners, invoke the typed callback and convert its result. Keep the host invocation inside the poll scope. Place the future before the first poll and retain the same storage if it waits. A concrete host error must remain available after resumption. A swapped-out handle can outlive the callback.

On 10,000 ready imports through call_async, the modified build took 142.36 µs and the combined parent took 149.37 µs (4.69% less time). Alpha 5 took 124.30 µs. Both orders improved the primary case. It still took 14.54% longer than alpha 5. The synchronous import control rose from 42.018 to 42.227 µs per 10,000 calls (0.50%). Two other controls improved and fourteen were inconclusive. The two deferred rows remained 25.56–26.16% slower than alpha 5.

The macOS arm64 build passed all 460 engine and VM release tests. These included 189 targeted checks and the two new cases below.

- `a_typed_import_preserves_its_host_error_on_resume`
- `a_typed_import_can_swap_its_environment_before_waiting`

See the [two-order experiment](../../records/RT-01k/02-experiment-and-benchmark.json) and [limitations](../../records/RT-01k/03-blast-radius.md). The benchmark applied the changes between `8044a2e6` and `18dbeac2` to the combined build. Linux remains untested.
