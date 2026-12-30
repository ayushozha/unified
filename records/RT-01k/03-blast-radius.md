# RT-01k · Impact and verification

## Results

On 10,000 ready imports through call_async, the modified build took 142.36 µs and the combined parent took 149.37 µs (4.69% less time). Alpha 5 took 124.30 µs. Both orders improved the primary case. It still took 14.54% longer than alpha 5. The synchronous import control rose from 42.018 to 42.227 µs per 10,000 calls (0.50%). Two other controls improved and fourteen were inconclusive. The two deferred rows remained 25.56–26.16% slower than alpha 5.

The primary case was `async_import/cranelift/async_import/call_async`. Each iteration of this case makes 10,000 imports. Wins and losses require disjoint confidence intervals in the same direction in both process orders. Each comparison covers six async_import rows and twelve call_paths controls.

| Baseline | Primary time (µs) | Wins | Losses | Unclear |
| --- | ---: | ---: | ---: | ---: |
| Combined parent `38472c53e5` | 149.37 | 3 | 1 | 14 |
| Wasmer Engine 8.0.0-alpha.5 `073cda1724` | 124.30 | 7 | 8 | 3 |

The primary case had p50, p95 and p99 batch averages of 142.69, 147.05, 147.38 µs, respectively. Combined parent measured 150.45, 152.80, 156.54 µs. Individual call tails remain unmeasured. See the [comparisons](comparisons.csv), [batch measurements](batches.csv) and [process memory](process-memory.csv).

## Compiled callback

For the measured one-argument host, the reusable future block shrank from 96 to 72 bytes. The poll went from three state tags to two. The outer native wrapper grew from 1,804 to 1,904 bytes of machine code. These are local arm64 code and layout measurements. Process memory is recorded separately.

## Verification

Only the two Rust files changed by `18dbeac2c3` over RT-01i were overlaid on the combined parent. Both matched the frozen files exactly. The engine and async suites passed 98 and 98 checks, respectively. Seven checks ran in both suites, giving 189 distinct targeted passes. The full engine and VM suite passed 460 checks with 0 ignored, including the targeted checks. All four AsyncEnv doctests and the native synchronous configuration check passed. All 14 guest outputs matched. The primary verdict is PASS. It covers only the difference from the combined parent. The parent row identifies its binary by hash. The alpha 5 row identifies the source revision.

| Area | Evidence and remaining checks |
| --- | --- |
| Memory | The owned callback and environment remain pinned inside the same heap block. A pending result transfers its box without moving the inner future. The 2 KiB limit on synchronous entry is unchanged. The driver reached sampled peaks of 20.33 MiB physical and 30.11 MiB RSS. Combined parent reached 20.45 and 30.22 MiB. macOS recorded no new page compression during the paired run. The system recorded 0 swap-outs. |
| Isolation | The callback starts under the same poll scope. Store access, interrupts, nested entries, and the raw result conversion keep their original checks. One test checked the same typed error on immediate and resumed calls. A second swapped a direct and registered environment before suspension and checked reclamation after cancellation and resume. |
| Sandbox boundary | The patch adds no unsafe operations or permissions. Existing access checks stay in force. Wrong-store access, pending cancellation and late environment reclamation passed in the release suite. |
| Platforms | Only macOS arm64 was measured. Linux x86_64 and arm64 remain unverified. |
| Compilers | The changed path is a native host callback. Cranelift passed. LLVM and Singlepass remain unverified. |
| Public API | The constructor is a private parameter to the native Rust helper. Callbacks retain their C signature, host data type, trait and error mapping. The Rust release checks passed. Separate C API and WASIX checks remain outstanding. |
| Rollback | This isolated branch depends on RT-01i. There is no persistent state to migrate. The complete source and test diff applied in reverse using git apply --reverse --check. No rollback was executed. |

Run `bash records/RT-01k/reproduce.sh` with the frozen bundle. Use `--check-inputs` to verify the manifests and scripts without timing. Promotion remains blocked until the outstanding checks and any regressions are resolved.

To stage a rollback in this worktree, run `git revert --no-commit 8044a2e622a0fdae11dcbd8f6fcf1823ecc879b2..HEAD`. After a merge, use `git revert -m 1 <merge_sha>`.
