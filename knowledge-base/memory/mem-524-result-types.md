# RT-01m · Direct result type copies during native calls

Retain the iterator copy of result types for ordinary calls. Direct slice copies lost time on returning calls in this trial. A wrapped call can grow the function list and enter another function between retries. Keep owned result types across the call. The performance decision here is confined to the copy method in call_wasm.

A two-input addition through Function::call took 45.659 ns, compared with 40.829 ns for the combined parent (11.83% more time). Alpha 5 took 41.260 ns. For the no-op the times were 16.997 ns for the trial, 18.450 ns for the parent and 17.258 ns for alpha 5. The primary case regressed across all four passes. Adding this change atop RT-01l also cost 11.92% on the primary case. The measured arm64 binary calls memcpy even for the small inline result type copy. The timing does not isolate the cost of that function.

The measured macOS arm64 build passed 189 distinct targeted release tests. The following cases cover this change.

- `plain_calls_copy_empty_inline_and_spilled_result_types`
- `wrapped_results_survive_nested_calls_and_function_list_growth`

See the [four-pass experiment](../../records/RT-01m/02-experiment-and-benchmark.json) and [limitations](../../records/RT-01m/03-blast-radius.md). The result applies to the combined benchmark overlay from the local branch `feat/rt-01m-result-types` at `e097417c91`. The 19 engine suites passed 197 checks on each Linux guest, arm64 and x86_64. Linux timings remain unmeasured.
