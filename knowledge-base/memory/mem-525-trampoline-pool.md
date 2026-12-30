# ENG-06f · Cranelift’s call and import pool

Call and import shims can use the current module’s private Rayon pool when there are no callbacks or installed caller pool. Preserve the caller’s execution context when a progress or compiler callback is present or a caller pool is active. A fresh-process test can reserve Rayon’s global pool after compiling a checked module.

The median first construction took 2,416.40 µs compared with 2,689.38 µs for the earlier cap. It was faster in 8 of 10 process pairs. The median bounds across different programs overlapped. Steady-state compilation of the counter module changed from 196.44 to 201.07 µs (+2.36%, loss). The median across the six small benchmarks went from 204.25 to 210.92 µs. On 19 additional inputs there were 0 wins, 0 losses and 19 unclear results against the earlier worker cap. Each of the six small benchmarks took 2.36% to 3.59% longer. Adding this change to ENG-06g slowed four of them and added 11.01% to the two-body case. Exclude this trial from the recommended build.

The engine and VM passed 462 native release checks with no ignored cases. These include the targeted suites. The separate compiler suite passed 3 checks. All 123 Python SDK checks passed on each of the reference, trial and combined builds. The combined build and SDK baseline each passed 62 world tests. Eight measurement-only tests were ignored on both. The following cases cover this change.

- `trampoline_dispatch_keeps_private_and_caller_pools_separate`
- `ordinary_compilation_leaves_global_pool_configuration_to_the_embedder`
- `cranelift_trampoline_progress_can_reenter_and_abort_on_the_caller`
- `private_trampolines_keep_dynamic_imports_and_fuel_traps`

See the [experiment](../../records/ENG-06f/02-experiment-and-benchmark.json) and [limitations](../../records/ENG-06f/03-blast-radius.md). The result applies to the combined benchmark overlay from the local branch `feat/eng-06f-trampoline-pool` at `cf51a26650`. The arm64 and x86_64 Linux guests each passed 199 checks in 19 engine suites. Separate compiler tests ran only on macOS. Linux timings remain unmeasured.
