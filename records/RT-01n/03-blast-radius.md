# RT-01n · Impact and verification

## Results

A two-input addition through Function::call took 36.720 ns, compared with 41.094 ns for the RT-01l parent (10.64% less time). Alpha 5 took 38.677 ns. For the no-op the times were 17.815 ns for the trial, 17.970 ns for the parent and 16.818 ns for alpha 5. The 20-argument case took 2.35% longer than RT-01l, with three losses and one inconclusive pass. Against main it lost all four passes (+3.03%). The basic static call also lost 0.72% against main. Keep both controls under review. Against alpha 5, addition used 5.06% less time with only three clear passes. The empty call was 5.93% slower.

The primary case was `call_paths/into_guest/function_call_add`. Each iteration measures two i32 inputs and one result through Function::call. Wins and losses require disjoint confidence intervals in the same direction in all four passes. Each comparison covers twelve call_paths, four static_and_dynamic_functions and six async_import cases.

| Baseline | Primary time (ns) | Wins | Losses | Unclear |
| --- | ---: | ---: | ---: | ---: |
| RT-01l parent `038874fddf` | 41.094 | 2 | 0 | 20 |
| Wasmer Engine 8.0.0-alpha.5 `073cda1724` | 38.677 | 6 | 8 | 8 |
| Earlier combined parent `24501d1c57` | 41.304 | 5 | 0 | 17 |
| Unified main `2cff8de29a` | 40.553 | 17 | 2 | 3 |

The primary case had p50, p95 and p99 batch averages of 36.813, 38.857, 39.073 ns, respectively. RT-01l parent measured 40.905, 41.942, 42.168 ns. Individual call tails remain unmeasured. See the [comparisons](comparisons.csv), [batch measurements](batches.csv) and [process memory](process-memory.csv).

## All 22 cases

Negative changes mean lower latency. Async import rows time 10,000 calls. Other rows show nanoseconds per call.

| Case | Unit | RT-01n | RT-01l | Change vs RT-01l | Change vs alpha 5 |
| --- | --- | ---: | ---: | ---: | ---: |
| `async_import/call` | µs / 10k | 97.991 | 96.738 | +1.30% (unclear) | -21.10% (win) |
| `async_import/call_async` | µs / 10k | 150.101 | 149.646 | +0.30% (unclear) | +20.40% (loss) |
| `deferred_import/call` | µs / 10k | 58.206 | 58.403 | -0.34% (unclear) | +26.44% (loss) |
| `deferred_import/call_async` | µs / 10k | 58.263 | 58.522 | -0.44% (unclear) | +26.76% (loss) |
| `sync_import/call` | µs / 10k | 42.041 | 42.126 | -0.20% (unclear) | -2.46% (unclear) |
| `sync_import/call_async` | µs / 10k | 42.017 | 42.094 | -0.18% (unclear) | -2.57% (unclear) |
| `from_guest/import_dynamic` | ns | 28.075 | 28.013 | +0.22% (unclear) | +2.13% (loss) |
| `from_guest/import_dynamic_with_env` | ns | 29.044 | 29.064 | -0.07% (unclear) | +2.33% (loss) |
| `from_guest/import_typed` | ns | 4.328 | 4.343 | -0.34% (unclear) | +0.49% (unclear) |
| `from_guest/import_typed_calling_back_into_the_guest` | ns | 23.124 | 23.150 | -0.11% (unclear) | -6.07% (unclear) |
| `from_guest/import_typed_calling_back_into_the_guest_on_wasm_stack` | ns | 38.716 | 39.742 | -2.58% (unclear) | +8.91% (loss) |
| `from_guest/import_typed_on_wasm_stack` | ns | 3.010 | 3.005 | +0.17% (unclear) | -7.11% (win) |
| `from_guest/import_typed_with_env` | ns | 5.685 | 5.667 | +0.32% (unclear) | -2.28% (win) |
| `from_guest/import_typed_with_env_on_wasm_stack` | ns | 3.791 | 3.785 | +0.14% (unclear) | -6.69% (win) |
| `into_guest/function_call_add` | ns | 36.720 | 41.094 | -10.64% (win) | -5.06% (unclear) |
| `into_guest/function_call_noop` | ns | 17.815 | 17.970 | -0.86% (win) | +5.93% (loss) |
| `into_guest/typed_call_add` | ns | 13.539 | 13.597 | -0.43% (unclear) | -1.45% (win) |
| `into_guest/typed_call_no_args` | ns | 12.636 | 12.674 | -0.30% (unclear) | -0.40% (unclear) |
| `basic dynfunc` | ns | 39.455 | 44.787 | -11.90% (unclear) | +7.62% (unclear) |
| `basic dynfunc with many args` | ns | 88.057 | 86.039 | +2.35% (unclear) | +7.32% (loss) |
| `basic static func` | ns | 13.295 | 13.174 | +0.92% (unclear) | -1.63% (win) |
| `basic static func with many args` | ns | 24.779 | 24.802 | -0.09% (unclear) | -1.19% (unclear) |

The earlier RT-01l experiment flagged a 0.95% increase on typed addition. In these four passes the RT-01l comparison against the same combined parent was +0.54% (unclear). With the buffer change the comparison against that parent was +0.11% (unclear). The patch does not modify the typed routine. Differences on untouched paths need independent confirmation. See the [parent controls](parent-controls.csv).

## Native entry code

The revision-specific macOS arm64 disassembly confirms that the temporary move disappeared in both measured executables. The table lists the changed instruction ranges in the corresponding frozen binaries.

| Driver | Earlier move (RT-01l) | Direct zeroing (RT-01n) |
| --- | --- | --- |
| `call_paths` | `0x100007e30–0x100007e54` | `0x100007e0c–0x100007e24` |
| `static_and_dynamic_functions` | `0x10001c2d8–0x10001c2fc` | `0x100029000–0x100029018` |

The earlier code loaded and stored four pairs of 16-byte registers and one more 16-byte register. The new code zeroes the local array using four paired stores. Both builds still copy the result types before guest entry. Counting instructions on the inline route from the capacity comparison through the branch to argument handling gives 31 to 18 for an empty call and 39 to 17 for two arguments. These are manual control-flow counts. They do not measure processor cycles.

The native stack frame grew from 928 to 944 bytes including saved registers. This is a 16-byte increase per simultaneous entry into the measured routine. Deep recursion and other architectures may differ. Recheck code generation and stack use on each target before promotion.

## Verification

The measured build adds the two Rust files changed by `88a07721bb` to RT-01l. Both matched the frozen files exactly. The engine and async suites passed 102 and 96 checks, respectively. Seven checks ran in both suites, giving 191 distinct targeted passes. The full engine and VM suite passed 462 checks with 0 ignored, including the targeted checks. Separate doctests and the sync-only feature configuration were outside this run. All 14 guest outputs matched. The primary verdict is PASS. It covers only the difference from the RT-01l parent. The first and third rows identify their binaries by hash. The alpha 5 row identifies the source revision. The initial nightly formatter was unavailable. Stable rustfmt 1.11.0 passed on all 2 Rust files in this change. Three other files in the combined build failed the aggregate Rust formatting check.

| Area | Evidence and remaining checks |
| --- | --- |
| Memory | The same eight-slot capacity bounds the zeroed local array. A wider call uses a vector with the exact slot count. Both paths borrow the larger of the argument and result counts. The driver reached sampled peaks of 20.92 MiB physical and 30.72 MiB RSS. RT-01l parent reached 20.92 and 30.66 MiB. macOS recorded no new page compression during the paired run. The system recorded 0 swap-outs. The measured stack frame grew 16 bytes, from 928 to 944 bytes including register saves. |
| Isolation | Every invocation owns its storage and copies its result types before entering the guest. A retry still restores the original inputs. No state moves into a cache or thread-local variable. The tests cover empty, one, eight and nine values in both directions. Vector results exercise all 16 bytes. An invalid ninth argument failed before guest entry. A second test caught an unreachable trap, entered a nested call and retried the original twice. |
| Sandbox boundary | The patch adds no unsafe operations or permissions. Existing access checks stay in force. Wrong-store access, pending cancellation and late environment reclamation passed in the release suite. |
| Platforms | Correctness was checked on macOS arm64 and both Linux guests. Linux arm64 and x86_64 each passed 199 engine checks under QEMU. Only macOS has native timings. |
| Compilers | The changed path is native guest entry. Cranelift passed. LLVM and Singlepass remain unverified. |
| Public API | The public API, return conversion and wrapper contracts are unchanged. Async, typed and raw call paths retain their existing storage. The Rust release checks passed. Separate C API and WASIX checks remain outstanding. |
| Rollback | This isolated branch starts at RT-01l. There is no persistent state to migrate. The complete source and test diff applied in reverse using git apply --reverse --check. No rollback was executed. |

Run `bash records/RT-01n/reproduce.sh` with the frozen bundle. Use `--check-inputs` to verify the manifests and scripts without timing. Promotion remains blocked until the outstanding checks and any regressions are resolved.

To stage a rollback in this worktree, run `git revert --no-commit bd7efd9a8214563da6125eec8b3e4b4977565601..HEAD`. After a merge, use `git revert -m 1 <merge_sha>`.
