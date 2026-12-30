# RT-01n · Ordinary native call storage

The synchronous native trampoline can borrow a prefix of an eight-slot stack array or a vector for wider calls. Initialize every slot. Keep the result types owned across guest entry and restore the input slots before a wrapper retries.

A two-input addition through Function::call took 36.720 ns, compared with 41.094 ns for the RT-01l parent (10.64% less time). Alpha 5 took 38.677 ns. For the no-op the times were 17.815 ns for the trial, 17.970 ns for the parent and 16.818 ns for alpha 5. The 20-argument case took 2.35% longer than RT-01l, with three losses and one inconclusive pass. Against main it lost all four passes (+3.03%). The basic static call also lost 0.72% against main. Keep both controls under review. Against alpha 5, addition used 5.06% less time with only three clear passes. The empty call was 5.93% slower.

The measured macOS arm64 build passed 191 distinct targeted release tests. The following cases cover this change.

- `native_call_slots_fit_both_arguments_and_results`
- `wide_call_retries_after_a_trap_and_nested_entry`

See the [four-pass experiment](../../records/RT-01n/02-experiment-and-benchmark.json) and [limitations](../../records/RT-01n/03-blast-radius.md). The result applies to the combined benchmark overlay from the local branch `feat/rt-01n-call-buffer` at `88a07721bb`. The 19 engine suites passed 199 checks on each Linux guest, arm64 and x86_64. Linux timings remain unmeasured.
