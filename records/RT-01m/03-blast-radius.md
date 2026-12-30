# RT-01m · Impact and verification

## Results

A two-input addition through Function::call took 45.659 ns, compared with 40.829 ns for the combined parent (11.83% more time). Alpha 5 took 41.260 ns. For the no-op the times were 16.997 ns for the trial, 18.450 ns for the parent and 17.258 ns for alpha 5. The primary case regressed across all four passes. Adding this change atop RT-01l also cost 11.92% on the primary case. The measured arm64 binary calls memcpy even for the small inline result type copy. The timing does not isolate the cost of that function.

The primary case was `call_paths/into_guest/function_call_add`. Each iteration measures two i32 inputs and one result through Function::call. Wins and losses require disjoint confidence intervals in the same direction in all four passes. Each comparison covers twelve call_paths, four static_and_dynamic_functions and six async_import cases.

| Baseline | Primary time (ns) | Wins | Losses | Unclear |
| --- | ---: | ---: | ---: | ---: |
| Combined parent `24501d1c57` | 40.829 | 4 | 2 | 16 |
| Wasmer Engine 8.0.0-alpha.5 `073cda1724` | 41.260 | 6 | 6 | 10 |
| Unified main `2cff8de29a` | 42.441 | 16 | 2 | 4 |

The primary case had p50, p95 and p99 batch averages of 45.642, 46.967, 47.778 ns, respectively. Combined parent measured 40.794, 41.781, 42.281 ns. Individual call tails remain unmeasured. See the [comparisons](comparisons.csv), [batch measurements](batches.csv) and [process memory](process-memory.csv).

## Applying both changes

With RT-01l already applied, the primary case changed from 41.733 to 46.709 ns (loss). The secondary case changed from 18.410 to 16.941 ns (win). This separate [paired comparison](combined.csv) adds only the local patch to `dynamic`, resulting in `callbacks`. The primary verdict covers the isolated patch. With both changes, macOS passed 462 checks and each Linux guest passed 199, including all four additional tests.

## Verification

Only the two Rust files changed by `e097417c91` over main were overlaid on the combined parent. Both matched the frozen files exactly. The engine and async suites passed 100 and 96 checks, respectively. Seven checks ran in both suites, giving 189 distinct targeted passes. The full engine and VM suite passed 460 checks with 0 ignored, including the targeted checks. Separate doctests and the sync-only feature configuration were outside this run. All 14 guest outputs matched. The primary verdict is FAIL. It covers only the difference from the combined parent. The parent row identifies its binary by hash. The alpha 5 row identifies the source revision.

| Area | Evidence and remaining checks |
| --- | --- |
| Memory | The code keeps an independent, owned copy in the same SmallVec. The direct slice copy retains the inline capacity and the fallback to heap storage. No borrow of the store crosses a call. The driver reached sampled peaks of 20.94 MiB physical and 30.77 MiB RSS. Combined parent reached 20.84 and 30.86 MiB. macOS recorded no new page compression during the paired run. The system recorded 0 swap-outs. |
| Isolation | Each entry owns its result metadata. A wrapper can grow the function list, run another call and retry the original. Store checks, traps, cancellation and async control flow are untouched. One test checks zero, one, eight and nine numeric results, including vectors. A second grows the function list and runs a nested call between attempts. The final results include the original external reference. |
| Sandbox boundary | The patch adds no unsafe operations or permissions. Existing access checks stay in force. Wrong-store access, pending cancellation and late environment reclamation passed in the release suite. |
| Platforms | Correctness was checked on macOS arm64 and both Linux guests. Linux arm64 and x86_64 each passed 197 engine checks under QEMU. Only macOS has native timings. |
| Compilers | The changed path is native guest entry. Cranelift passed. LLVM and Singlepass remain unverified. |
| Public API | The public API, result conversion, host callback signature and retry behavior are unchanged. The adjacent call_raw already uses the same slice copy. The Rust release checks passed. Separate C API and WASIX checks remain outstanding. |
| Rollback | This isolated branch starts directly from main. There is no persistent state to migrate. The complete source and test diff applied in reverse using git apply --reverse --check. No rollback was executed. |

Run `bash records/RT-01m/reproduce.sh` with the frozen bundle. Use `--check-inputs` to verify the manifests and scripts without timing. Promotion remains blocked until the outstanding checks and any regressions are resolved.

To stage a rollback in this worktree, run `git revert --no-commit 2cff8de29af3993493ab646fd029f4b62b29ae37..HEAD`. After a merge, use `git revert -m 1 <merge_sha>`.
