# RT-01j · Impact and verification

## Results

With RT-01h, 10,000 ready deferred imports under call took 58.62 µs, down 16.21% from 69.95 µs on RT-01h alone and 31.98% from 86.18 µs on main. The call_async case improved 13.98% against RT-01h. No control regressed conclusively against RT-01h. Against main, sync_import/call_async regressed 1.05%. Alpha 5 won all six rows, taking 46.41 µs on the primary case, which leaves this branch 26.30% slower.

The primary case was `async_import/cranelift/deferred_import/call`. Each iteration makes 10,000 imports. Wins and losses require disjoint confidence intervals in the same direction in both process orders. Each comparison covers six cases.

| Baseline | Primary time (µs) | Wins | Losses | Unclear |
| --- | ---: | ---: | ---: | ---: |
| RT-01h `3a8b404db2` | 69.95 | 2 | 0 | 4 |
| Unified main `2cff8de29a` | 86.18 | 4 | 1 | 1 |
| Wasmer Engine 8.0.0-alpha.5 `073cda1724` | 46.41 | 0 | 6 | 0 |

The primary case had p50, p95 and p99 batch averages of 58.65, 59.95, 60.58 µs, respectively. RT-01h measured 69.80, 71.68, 72.63 µs. Individual call tails remain unmeasured. See the [comparisons](comparisons.csv), [batch measurements](batches.csv) and [process memory](process-memory.csv).

## Verification

All changed Rust files at `629659b9a3` matched the frozen release build inputs. The engine and async suites passed 84 and 91 checks, respectively. Four allocation checks ran in both suites, giving 171 distinct passes. All 14 guest outputs matched. The source and tests are an exact copy of the measured patch on RT-01h. This build excludes the other follow-up.

| Area | Evidence and remaining checks |
| --- | --- |
| Memory | The explicit release consumes the current owner only after the outcome exists. On early returns and unwinding the original automatic drop remains. Pending work keeps its own environment. The driver reached sampled peaks of 20.53 MiB physical and 30.34 MiB RSS. RT-01h reached 20.33 and 30.16 MiB. System compression was not recorded. |
| Isolation | The callback can exchange a registered handle for a direct one. Destruction matches the owner left by that callback. Store identity and access checks are unchanged. A host swaps the handles and returns the replacement value. The test checks the live environment count after reclamation and after dropping the escaped handle. |
| Sandbox boundary | The patch adds no unsafe operations or permissions. Existing access checks stay in force. Wrong-store access, pending cancellation and late environment reclamation passed in the release suite. |
| Platforms | Only macOS arm64 was measured. Linux x86_64 and arm64 remain unverified. |
| Compilers | The changed path is a native host callback. Cranelift passed. LLVM and Singlepass remain unverified. |
| Public API | Only a crate-private native helper was added. Both branches still convert results or arrange pending work before releasing the environment. The Rust release checks passed. Separate C API and WASIX checks remain outstanding. |
| Rollback | This isolated change depends on RT-01h. There is no persistent state to migrate. The complete source and test diff applied in reverse using git apply --reverse --check. No rollback was executed. |

Run `bash records/RT-01j/reproduce.sh` with the frozen bundle. Use `--check-inputs` to verify the manifests and scripts without timing. The primary case passed. Promotion remains blocked until the outstanding checks and any regressions are resolved.

To stage a rollback in this worktree, run `git revert --no-commit 82b47f2f738dcac3f5ecff381adce74ca4e6ecff..HEAD`. After a merge, use `git revert -m 1 <merge_sha>`.
