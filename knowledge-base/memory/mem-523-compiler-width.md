# ENG-06e · Cranelift compiler worker limits

A compiler pool can size itself by the total number of local bodies, imported functions and signatures, within the existing thread limit. Keep a private pool for each compilation. That pool serves source maps, code generation and the linker. Modules with no code still need a worker. Separate trampoline iterators run outside this pool.

Compiling counter took 195.93 µs, 78.27% less time than the combined parent at 901.63 µs. Alpha 5 took 910.03 µs and Wasmer 7.6 took 385.16 µs. All six small labels were faster than all three baselines. The median across those labels fell from 910.01 to 204.48 µs versus the combined parent. The 11.56 ms argon2 result was inconclusive versus that parent and alpha 5, and 7.28% slower than 7.6.

The measured macOS arm64 build passed 460 engine and VM checks plus one compiler unit test after the trace assertion was corrected. The first revision reproduced a zero-frame leaf trap on both unchanged baselines. The following cases cover this change.

- `small_cranelift_pools_preserve_progress_validation_and_traps`
- `worker_count_respects_code_objects_and_configured_limit`
- `a_small_cranelift_pool_keeps_both_guest_trap_frames`

See the [two-pass experiment](../../records/ENG-06e/02-experiment-and-benchmark.json) and [limitations](../../records/ENG-06e/03-blast-radius.md). The result applies to the combined benchmark overlay from the local branch `feat/eng-06e-compiler-width` at `868d592fab`. The 19 engine suites passed 197 checks on each Linux guest, arm64 and x86_64. Linux timings remain unmeasured.
