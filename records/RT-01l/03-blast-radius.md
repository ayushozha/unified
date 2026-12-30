# RT-01l · Impact and verification

## Results

One dynamic import took 28.684 ns, compared with 30.535 ns for the combined parent (6.06% less time). Alpha 5 took 28.225 ns. With an environment the times were 30.005 ns for the trial, 31.105 ns for the parent and 29.282 ns for alpha 5. The typed addition control moved from 13.76 to 13.89 ns, a 0.95% loss across all four passes on a path outside the change. Check it again before promotion. The separate sweep found three wins, no losses and eleven inconclusive cases against the parent.

The primary case was `call_paths/from_guest/import_dynamic`. Each iteration of this case measures one i32 input and includes the guest loop cost. Wins and losses require disjoint confidence intervals in the same direction in all four passes. Each comparison covers twelve call_paths, four static_and_dynamic_functions and six async_import cases.

| Baseline | Primary time (ns) | Wins | Losses | Unclear |
| --- | ---: | ---: | ---: | ---: |
| Combined parent `24501d1c57` | 30.535 | 4 | 1 | 17 |
| Wasmer Engine 8.0.0-alpha.5 `073cda1724` | 28.225 | 7 | 8 | 7 |
| Unified main `2cff8de29a` | 33.461 | 14 | 0 | 8 |

The primary case had p50, p95 and p99 batch averages of 28.636, 29.481, 30.608 ns, respectively. Combined parent measured 30.463, 31.655, 32.626 ns. Individual call tails remain unmeasured. See the [comparisons](comparisons.csv), [batch measurements](batches.csv) and [process memory](process-memory.csv).

## Argument counts

A separate driver timed seven signatures with and without a host environment. Each build ran in six processes. The table shows median nanoseconds per call over 144 batches of 160,000 calls per cell. Negative changes mean lower latency. A win or loss requires disjoint pooled median bounds and the same direction in every process pair. The original inline buffer already avoided a heap allocation for a single input. Wider calls retain the existing buffer path.

| Host | Inputs | Alpha 5 | Unified main | Combined parent | Trial | Change vs parent | Result |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| ordinary | 0 | 27.650 | 30.435 | 28.482 | 28.538 | +0.20% | unclear |
| environment | 0 | 28.207 | 32.192 | 28.841 | 27.901 | -3.26% | win |
| ordinary | 1 | 27.971 | 32.869 | 30.551 | 29.346 | -3.94% | win |
| environment | 1 | 30.551 | 34.424 | 31.727 | 29.647 | -6.56% | win |
| ordinary | 2 | 30.951 | 38.038 | 35.264 | 35.292 | +0.08% | unclear |
| environment | 2 | 33.407 | 39.475 | 36.102 | 36.009 | -0.26% | unclear |
| ordinary | 4 | 35.488 | 42.573 | 40.862 | 40.581 | -0.69% | unclear |
| environment | 4 | 37.888 | 43.828 | 41.832 | 41.276 | -1.33% | unclear |
| ordinary | 8 | 45.442 | 55.153 | 54.435 | 53.969 | -0.86% | unclear |
| environment | 8 | 47.923 | 56.911 | 55.067 | 54.703 | -0.66% | unclear |
| ordinary | 9 | 74.491 | 96.096 | 90.880 | 91.895 | +1.12% | unclear |
| environment | 9 | 76.389 | 97.688 | 92.114 | 93.781 | +1.81% | unclear |
| ordinary | 16 | 93.961 | 119.469 | 115.681 | 117.742 | +1.78% | unclear |
| environment | 16 | 99.731 | 122.395 | 118.774 | 118.072 | -0.59% | unclear |

These checks are separate from the primary results. See [all argument-count comparisons](arity.csv) and [process peaks](arity-memory.csv). The system recorded 0 new page compressions and 0 swap-outs during these checks.

## Applying both changes

With RT-01m already applied, the primary case changed from 30.499 to 30.368 ns (unclear). The secondary case changed from 31.685 to 30.244 ns (win). This separate [paired comparison](combined.csv) adds only the local patch to `results`, resulting in `callbacks`. The primary verdict covers the isolated patch. With both changes, macOS passed 462 checks and each Linux guest passed 199, including all four additional tests.

## Verification

Only the two Rust files changed by `25934d6aef` over RT-01e were overlaid on the combined parent. Both matched the frozen files exactly. The engine and async suites passed 100 and 96 checks, respectively. Seven checks ran in both suites, giving 189 distinct targeted passes. The full engine and VM suite passed 460 checks with 0 ignored, including the targeted checks. Separate doctests and the sync-only feature configuration were outside this run. All 14 guest outputs matched. The primary verdict is PASS. It covers only the difference from the combined parent. The parent row identifies its binary by hash. The alpha 5 row identifies the source revision.

| Area | Evidence and remaining checks |
| --- | --- |
| Memory | Each invocation owns the decoded values on its stack. The zero-argument path reads no slots. One input uses a local array. Multiple inputs keep the previous SmallVec, including its spill behavior. The driver reached sampled peaks of 20.84 MiB physical and 30.59 MiB RSS. Combined parent reached 20.84 and 30.86 MiB. macOS recorded no new page compression during the paired run. The system recorded 0 swap-outs. |
| Isolation | Recursive calls use distinct argument slices. The native decoder, callback environment, result checks and trap path remain in place. This change does not touch suspension or cancellation. One test checks invalid inputs followed by 0, 1, 2 and 9 valid arguments. Another rejects a foreign reference, re-enters the same host with a different reference and verifies that both values survive. Store reclamation frees all the handles. |
| Sandbox boundary | The patch adds no unsafe operations or permissions. Existing access checks stay in force. Wrong-store access, pending cancellation and late environment reclamation passed in the release suite. |
| Platforms | Correctness was checked on macOS arm64 and both Linux guests. Linux arm64 and x86_64 each passed 197 engine checks under QEMU. Only macOS has native timings. |
| Compilers | The changed path is a native host callback. Cranelift passed. LLVM and Singlepass remain unverified. |
| Public API | The existing callback still receives a borrowed slice of Value. Host data, public types, caller ABI and lifetime rules remain unchanged. The Rust release checks passed. Separate C API and WASIX checks remain outstanding. |
| Rollback | This isolated branch depends on RT-01e. There is no persistent state to migrate. The complete source and test diff applied in reverse using git apply --reverse --check. No rollback was executed. |

Run `bash records/RT-01l/reproduce.sh` with the frozen bundle. Use `--check-inputs` to verify the manifests and scripts without timing. Promotion remains blocked until the outstanding checks and any regressions are resolved.

To stage a rollback in this worktree, run `git revert --no-commit 01731d1cbeaf4f8bc1278130274544fd7f1f83a3..HEAD`. After a merge, use `git revert -m 1 <merge_sha>`.

## Follow-up

The repeat improved both dynamic imports against the combined parent in every pass. Both still took longer than alpha 5. The earlier typed addition regression did not repeat consistently. The basic dynamic guest call lost all four passes against main, with 9.63% more time in the overall estimate. It was inconclusive against the combined parent. See the [second four-pass study](04-confirmation.md).
