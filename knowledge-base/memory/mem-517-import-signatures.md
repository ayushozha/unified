# RT-01g · Function signature comparisons

Matching functions can compare borrowed signatures. A mismatch still needs the original diagnostic, including both expected and supplied types. Only accept full equality of parameter and result lists on the short path. Keep the original resolution and runtime-size checks for all other cases. Check store identity before linking. Never carry the borrowed signature across trampoline installation.

Comparing exact function signatures by reference cut setup time by 18.86%, 20.13% and 19.47% against main at 10, 100 and 1,000 imports. The isolated change took 8.68% and 1.30% longer than alpha 5 at 10 and 1,000 imports. The 100-import result was inconclusive. The 1,000-import p99 batch average was 411.38 µs.

The macOS arm64 build passed 87 release tests. Three cases cover this change.

- `native_imports::bad_imports_report_the_expected_and_supplied_types`
- `native_imports::typed_and_dynamic_functions_link_and_run`
- `resolving_a_matching_function_allocates_only_the_import_array`

See the [two-order experiment](../../records/RT-01g/02-experiment-and-benchmark.json) and [limitations](../../records/RT-01g/03-blast-radius.md). The result applies to the local branch `feat/rt-01g-import-signatures` at `601f61e4fa`. Linux remains untested.
