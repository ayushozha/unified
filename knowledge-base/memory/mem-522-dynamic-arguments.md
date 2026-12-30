# RT-01l · Small argument lists in dynamic host calls

Empty and single-argument callbacks can use local slices while wider signatures keep their inline buffer. Keep the same native Value decoder for references and numbers. Separate local storage per call lets an outer callback inspect its argument again after re-entry.

One dynamic import took 28.684 ns, compared with 30.535 ns for the combined parent (6.06% less time). Alpha 5 took 28.225 ns. With an environment the times were 30.005 ns for the trial, 31.105 ns for the parent and 29.282 ns for alpha 5. The typed addition control moved from 13.76 to 13.89 ns, a 0.95% loss across all four passes on a path outside the change. Check it again before promotion. The separate sweep found three wins, no losses and eleven inconclusive cases against the parent.

The measured macOS arm64 build passed 189 distinct targeted release tests. The following cases cover this change.

- `dynamic_arguments_keep_their_order_across_buffer_sizes`
- `a_nested_dynamic_call_preserves_the_outer_reference`

See the [four-pass experiment](../../records/RT-01l/02-experiment-and-benchmark.json) and [limitations](../../records/RT-01l/03-blast-radius.md). The result applies to the combined benchmark overlay from the local branch `feat/rt-01l-dynamic-arguments` at `25934d6aef`. The 19 engine suites passed 197 checks on each Linux guest, arm64 and x86_64. Linux timings remain unmeasured.

## Follow-up

The repeat improved both dynamic imports against the combined parent in every pass. Both still took longer than alpha 5. The earlier typed addition regression did not repeat consistently. The basic dynamic guest call lost all four passes against main, with 9.63% more time in the overall estimate. It was inconclusive against the combined parent. See the [second four-pass study](../../records/RT-01l/04-confirmation.md).
