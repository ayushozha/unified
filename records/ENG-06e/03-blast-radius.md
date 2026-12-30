# ENG-06e · Impact and verification

## Results

Compiling counter took 195.93 µs, 78.27% less time than the combined parent at 901.63 µs. Alpha 5 took 910.03 µs and Wasmer 7.6 took 385.16 µs. All six small labels were faster than all three baselines. The median across those labels fell from 910.01 to 204.48 µs versus the combined parent. The 11.56 ms argon2 result was inconclusive versus that parent and alpha 5, and 7.28% slower than 7.6.

The primary case was `small_benches/exec/cranelift/counter`. One iteration creates and drops a Store and Module using an existing Engine. A win or loss requires disjoint confidence intervals in the same direction in both passes. Each comparison includes six small labels covering five distinct inputs, plus argon2. The counter and primes fixtures are byte-identical.

| Baseline | Primary time (µs) | Wins | Losses | Unclear |
| --- | ---: | ---: | ---: | ---: |
| Combined parent `cd2d1fc40f` | 901.63 | 6 | 0 | 1 |
| Wasmer Engine 8.0.0-alpha.5 `073cda1724` | 910.03 | 6 | 0 | 1 |
| Wasmer 7.6 `5684dea91d` | 385.16 | 6 | 1 | 0 |

The primary case had p50, p95 and p99 batch averages of 194.77, 207.93, 230.25 µs, respectively. Combined parent measured 903.53, 948.04, 982.28 µs. Individual compilation tails remain unmeasured. See the [comparisons](comparisons.csv), [batch measurements](batches.csv) and [process memory](process-memory.csv).

## Worker limits

A separate driver timed complete compilations in four processes per build. The table shows median µs over 96 individual timings per cell, or 40 for the 1,024-function module. Negative changes mean lower latency. Each generated module uses a single signature. The default pool width reflects the object count and the 16-core machine. The compiler may schedule other tasks outside this private pool.

| Input | Trial workers at default | Parent default | Parent at 1 | Parent at 2 | Trial default | Change | Result |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| counter | 2 | 946.94 | 182.85 | 202.94 | 200.69 | -78.81% | win |
| functions_1 | 2 | 918.27 | 170.40 | 194.87 | 183.23 | -80.05% | win |
| functions_4 | 5 | 879.44 | 222.56 | 249.79 | 325.62 | -62.97% | win |
| functions_16 | 16 | 1263.19 | 427.98 | 466.83 | 1254.12 | -0.72% | unclear |
| functions_64 | 16 | 2165.92 | 1225.50 | 1268.35 | 2184.10 | +0.84% | unclear |
| functions_256 | 16 | 5843.90 | 4487.92 | 4432.83 | 5802.73 | -0.70% | unclear |
| functions_1024 | 16 | 19391.98 | 17939.83 | 17223.40 | 19358.23 | -0.17% | unclear |

See [the full sweep](scaling.csv) and [process peaks](scaling-memory.csv). The system recorded 0 new page compressions and 0 swap-outs during these checks. The six small fixtures contain one local function and one signature each. The new limit selects two workers. The argon2 fixture has 18 functions and eight signatures, leaving the default width at 16. Large Python modules and end-to-end startup were outside this trial.

## Initial trace assertion

The first test at `bf869e07` expected exactly one frame on a leaf division by zero. The original trial passed 458 checks and failed that one assertion. Main and the combined parent each reproduced it with two checks passing and one failing. All three returned the correct trap code and zero frames at an explicit one-worker limit, where pool width is unchanged. The fault instruction and the native frames are looked up independently in `lib/compiler/src/engine/trap/stack.rs`. The cause of the missing native frame on this Mac is unresolved.

Only the tests changed after this check. The updated test compares frame indices and offsets to the unchanged one-worker control. A nested unreachable trap must produce two guest frames in order. All four tests passed on both unmodified baselines with the revised tests. The experiment JSON pins the original failure logs and both reruns.

## Verification

Only the three Rust files changed by `868d592fab` over main were overlaid on the combined parent. All three matched the frozen files exactly. The engine and async suites passed 98 and 96 checks, respectively. Seven checks ran in both suites, giving 187 distinct targeted passes. The full engine and VM suite passed 460 checks with 0 ignored, including the targeted checks. One additional compiler unit test passed. Separate doctests and extra compiler configurations were outside this run. All 14 guest outputs matched. The primary verdict is PASS. It covers only the difference from the combined parent. The parent row identifies its binary by hash. The release rows identify source revisions.

| Area | Evidence and remaining checks |
| --- | --- |
| Memory | The compiler still creates and drops a private pool per module. One worker remains for modules without code. Saturating arithmetic keeps the bound within the configured maximum. The driver reached sampled peaks of 263.66 MiB physical and 281.08 MiB RSS. Combined parent reached 244.03 and 261.48 MiB. macOS recorded no new page compression during the paired run. The system recorded 0 swap-outs. |
| Isolation | No worker state is shared between compilations. Source map generation, cancellation, validation, trap metadata and artifact keys use their existing paths. Single-worker and larger limits covered an abort, completion on retry, import-only and empty modules, invalid Wasm and a division trap with matching frame indices and source offsets. An independent nested trap verified two frames in order. A valid call succeeded after the trap. |
| Sandbox boundary | The patch adds no unsafe operations or permissions. Existing access checks stay in force. Invalid Wasm was rejected. A runtime division by zero raised the expected trap before a successful retry. |
| Platforms | Correctness was checked on macOS arm64 and both Linux guests. Linux arm64 and x86_64 each passed 197 engine checks under QEMU. Only macOS has native timings. |
| Compilers | Only the native Cranelift backend changes. Cranelift passed. LLVM and Singlepass remain unverified. |
| Public API | The num_threads setting remains the upper bound for the private pool. Small modules can use fewer workers. Other parallel iterators outside the pool are unchanged. Public types and binary interfaces are unchanged. The Rust release checks passed. Separate C API and WASIX checks remain outstanding. |
| Rollback | This isolated branch starts from main. There is no persistent state to migrate. The complete source and test diff applied in reverse using git apply --reverse --check. No rollback was executed. |

Run `bash records/ENG-06e/reproduce.sh` with the frozen bundle. Use `--check-inputs` to verify the manifests and scripts without timing. Promotion remains blocked until the outstanding checks and any regressions are resolved.

To stage a rollback in this worktree, run `git revert --no-commit 2cff8de29af3993493ab646fd029f4b62b29ae37..HEAD`. After a merge, use `git revert -m 1 <merge_sha>`.
