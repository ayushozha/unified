# ENG-06g · Cranelift worker count by compilation stage

The widest stage can be estimated before building the pool from existing body buckets, signature and import counts, and the linker’s usual file group size. Use this estimate within the existing configured maximum. A metadata object guarantees one worker for an empty module. Source-map creation can overlap the bucket list and the linker may split groups sooner than estimated.

Steady-state compilation of the counter module changed from 196.44 to 176.22 µs (-10.29%, win). The median first construction took 2,444.04 µs compared with 2,689.38 µs for the earlier cap. It was faster in 10 of 10 process pairs. The median bounds across different programs overlapped. The median across the six small benchmarks went from 204.25 to 183.53 µs. On 19 additional inputs there were 14 wins, 0 losses and 5 unclear results against the earlier worker cap. All six small benchmarks improved. Each of the 14 additional modules with a reduced worker limit compiled faster. Results for the five unchanged controls were inconclusive. Adding ENG-06f slowed four of the six small benchmarks.

The engine and VM passed 461 native release checks with no ignored cases. These include the targeted suites. The separate compiler suite passed 2 checks. All 123 Python SDK checks passed on each of the reference, trial and combined builds. The combined build and SDK baseline each passed 62 world tests. Eight measurement-only tests were ignored on both. The following cases cover this change.

- `worker_count_preserves_import_signature_and_linker_parallelism`
- `stage_width_preserves_progress_for_empty_modules_and_aliases`

See the [experiment](../../records/ENG-06g/02-experiment-and-benchmark.json) and [limitations](../../records/ENG-06g/03-blast-radius.md). The result applies to the combined benchmark overlay from the local branch `feat/eng-06g-stage-width` at `a4ced5b42f`. The arm64 and x86_64 Linux guests each passed 198 checks in 19 engine suites. Separate compiler tests ran only on macOS. Linux timings remain unmeasured.
