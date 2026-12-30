# RT-01h · Impact and verification

## Results

Sharing the registered environment reduced time for 10,000 ready async imports from 163.54 to 148.33 µs (9.30%). Ready deferred imports fell from 86.18 to 69.95 µs (18.82%). Both entry modes improved for async and deferred imports. Neither synchronous control moved conclusively. Alpha 5 still won all six rows, including 125.14 and 46.41 µs on the two synchronous entries.

The primary case was `async_import/cranelift/async_import/call`. Each iteration makes 10,000 imports. Wins and losses require disjoint confidence intervals in the same direction in both process orders. Each comparison covers six cases.

| Baseline | Primary time (µs) | Wins | Losses | Unclear |
| --- | ---: | ---: | ---: | ---: |
| Unified main `2cff8de29a` | 163.54 | 4 | 0 | 2 |
| Wasmer Engine 8.0.0-alpha.5 `073cda1724` | 125.14 | 0 | 6 | 0 |

The primary case had p50, p95 and p99 batch averages of 148.28, 153.96, 157.24 µs, respectively. Unified main measured 163.52, 166.99, 171.21 µs. Individual call tails remain unmeasured. See the [comparisons](comparisons.csv), [batch measurements](batches.csv) and [process memory](process-memory.csv).

## Verification

All changed Rust files at `3a8b404db2` matched the frozen release build inputs. The engine and async suites passed 84 and 90 checks, respectively. Four allocation checks ran in both suites, giving 170 distinct passes. All 14 guest outputs matched. Four AsyncEnv documentation tests and a native check without the default feature set also passed.

| Area | Evidence and remaining checks |
| --- | --- |
| Memory | One extra Rc allocation per typed registration replaces repeated tracked handle clones. An escaped handle retains its environment. Setup cost was outside the timed loop. The driver reached sampled peaks of 20.33 MiB physical and 30.16 MiB RSS. Unified main reached 19.14 and 28.97 MiB. System compression was not recorded. |
| Isolation | The Rc belongs to a single thread. Every AsyncEnv retains the original store ID and the existing exclusive poll slice. A direct handle retains its own tracked lease. The escaped-handle test checks pending and cancelled calls, use after registration drop and eventual reclamation. A compile-fail test checks that AsyncEnv cannot be sent to another thread. |
| Sandbox boundary | The patch adds no unsafe operations or permissions. Existing access checks stay in force. Wrong-store access, pending cancellation and late environment reclamation passed in the release suite. |
| Platforms | Only macOS arm64 was measured. Linux x86_64 and arm64 remain unverified. |
| Compilers | The changed path is a native host callback. Cranelift passed. LLVM and Singlepass remain unverified. |
| Public API | AsyncOwner and the registration carrier are private. Each typed host-data cast uses the corresponding registered type. AsyncEnv is a public Rust type with a private, unspecified layout. The Rust release checks passed. Separate C API and WASIX checks remain outstanding. |
| Rollback | This isolated change depends on Unified main. There is no persistent state to migrate. The complete source and test diff applied in reverse using git apply --reverse --check. No rollback was executed. |

Run `bash records/RT-01h/reproduce.sh` with the frozen bundle. Use `--check-inputs` to verify the manifests and scripts without timing. The primary case passed. Promotion remains blocked until the outstanding checks and any regressions are resolved.

To stage a rollback in this worktree, run `git revert --no-commit 2cff8de29af3993493ab646fd029f4b62b29ae37..HEAD`. After a merge, use `git revert -m 1 <merge_sha>`.
