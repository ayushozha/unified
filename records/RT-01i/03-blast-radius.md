# RT-01i · Impact and verification

## Results

With RT-01h, 10,000 ready async imports under call took 96.95 µs, down 34.64% from 148.33 µs on RT-01h alone, 40.72% from 163.54 µs on main and 22.53% from 125.14 µs on alpha 5. Against RT-01h, async_import/call_async regressed 1.74% and sync_import/call regressed 1.22%. Against main, sync_import/call_async regressed 0.86%. Alpha 5 still won the other five rows.

The primary case was `async_import/cranelift/async_import/call`. Each iteration makes 10,000 imports. Wins and losses require disjoint confidence intervals in the same direction in both process orders. Each comparison covers six cases.

| Baseline | Primary time (µs) | Wins | Losses | Unclear |
| --- | ---: | ---: | ---: | ---: |
| RT-01h `3a8b404db2` | 148.33 | 1 | 2 | 3 |
| Unified main `2cff8de29a` | 163.54 | 4 | 1 | 1 |
| Wasmer Engine 8.0.0-alpha.5 `073cda1724` | 125.14 | 1 | 5 | 0 |

The primary case had p50, p95 and p99 batch averages of 97.23, 99.52, 100.70 µs, respectively. RT-01h measured 148.28, 153.96, 157.24 µs. Individual call tails remain unmeasured. See the [comparisons](comparisons.csv), [batch measurements](batches.csv) and [process memory](process-memory.csv).

## Verification

All changed Rust files at `fc170d6095` matched the frozen release build inputs. The engine and async suites passed 86 and 92 checks, respectively. Four allocation checks ran in both suites, giving 174 distinct passes. All 14 guest outputs matched. The source and tests are an exact copy of the measured patch on RT-01h. This build excludes the other follow-up.

| Area | Evidence and remaining checks |
| --- | --- |
| Memory | Only synchronous entries use a stack-pinned future of at most 2 KiB. This is a bound on the wrapper, not total stack usage. Larger and suspendable futures keep the original stable heap address. The driver reached sampled peaks of 20.42 MiB physical and 30.27 MiB RSS. RT-01h reached 20.33 and 30.16 MiB. System compression was not recorded. |
| Isolation | Only the callable is borrowed. The environment remains owned. The poll scope outlives in-place destruction, including cancellation and unwind. Reclamation cannot run during an active entry. Two storage tests cover small and large futures. Integration tests cover nested calls, normal results, pending traps, errors, panic recovery and store access during destruction. |
| Sandbox boundary | The patch adds no unsafe operations or permissions. Existing access checks stay in force. Wrong-store access, pending cancellation and late environment reclamation passed in the release suite. |
| Platforms | Only macOS arm64 was measured. Linux x86_64 and arm64 remain unverified. |
| Compilers | The changed path is a native host callback. Cranelift passed. LLVM and Singlepass remain unverified. |
| Public API | The helper is crate-private. A pending synchronous entry still produces YieldOutsideAsyncContext. Suspension and the public ABI are unchanged. The Rust release checks passed. Separate C API and WASIX checks remain outstanding. |
| Rollback | This isolated change depends on RT-01h. There is no persistent state to migrate. The complete source and test diff applied in reverse using git apply --reverse --check. No rollback was executed. |

Run `bash records/RT-01i/reproduce.sh` with the frozen bundle. Use `--check-inputs` to verify the manifests and scripts without timing. The primary case passed. Promotion remains blocked until the outstanding checks and any regressions are resolved.

To stage a rollback in this worktree, run `git revert --no-commit 82b47f2f738dcac3f5ecff381adce74ca4e6ecff..HEAD`. After a merge, use `git revert -m 1 <merge_sha>`.
