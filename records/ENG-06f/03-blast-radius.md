# ENG-06f · Impact and verification

## Results

The median first construction took 2,416.40 µs compared with 2,689.38 µs for the earlier cap. It was faster in 8 of 10 process pairs. The median bounds across different programs overlapped. Steady-state compilation of the counter module changed from 196.44 to 201.07 µs (+2.36%, loss). The median across the six small benchmarks went from 204.25 to 210.92 µs. On 19 additional inputs there were 0 wins, 0 losses and 19 unclear results against the earlier worker cap. Each of the six small benchmarks took 2.36% to 3.59% longer. Adding this change to ENG-06g slowed four of them and added 11.01% to the two-body case. Exclude this trial from the recommended build.

The primary measurement is the first native Program constructor in a fresh interpreter, compared with the same worker cap in widthpy. A win requires disjoint 95% median bounds and lower latency in each of ten paired processes. Compilation after warmup is a separate regression check. The primary verdict is FAIL. Promotion remains blocked.

## Native compilation after warmup

Each benchmark iteration creates and drops a store and a module on an existing engine. The six small labels cover five distinct inputs. Argon2 changed from 11,576.89 to 11,658.00 µs (+0.70%, unclear). Wins and losses require disjoint confidence intervals in the same direction in both orders.

| Reference | Counter (µs) | Wins | Losses | Unclear |
| --- | ---: | ---: | ---: | ---: |
| Existing worker cap `53bc28d1d3` | 196.44 | 0 | 6 | 1 |
| Wasmer Engine 8.0.0-alpha.5 `073cda1724` | 910.71 | 6 | 0 | 1 |
| Earlier combined parent `cd2d1fc40f` | 935.01 | 6 | 0 | 1 |

The first and third rows identify their binaries by hash. The alpha 5 row identifies the source revision. The counter module had p50, p95 and p99 batch averages of 202.47, 206.85, 213.74 µs, respectively. The earlier cap measured 196.19, 199.95, 203.05 µs. Individual compilation tails remain unmeasured. See [results](comparisons.csv), [batch measurements](batches.csv) and [process memory](process-memory.csv).

## Additional modules

Six alternating process pairs measured 14 compilations per module. Each process ran two warmups first. The 19 module hashes and outputs all matched. The first four rows compare `privatepool` with `widthok`. The last row compares `workerpair` with `buckets`.

| Inputs | Wins | Losses | Unclear |
| --- | ---: | ---: | ---: |
| bodies | 0 | 0 | 8 |
| wide | 0 | 0 | 3 |
| imports | 0 | 0 | 4 |
| signatures | 0 | 0 | 4 |
| Overall | 0 | 0 | 19 |
| Against alpha 5 | 5 | 1 | 13 |
| With the other trial applied | 3 | 1 | 15 |

Compilation uses the existing private pool only when the caller has no installed pool and there is no compiler or progress callback.

No holdout showed a confirmed slowdown against the earlier cap. Across six processes, the median sampled peak was 33.47 MiB footprint and 42.34 MiB resident, compared with 36.06 MiB footprint and 44.92 MiB resident for the earlier cap. These are whole-process observations over all 19 inputs. No per-input peak or separate system compression count is available for this study. See [individual cases](shapes.csv), [the combination](shapes-combined.csv) and [memory observations](shapes-memory.csv).

## First use from Python

Ten new processes per build rotated the first program. There were 5 distinct first programs across these starts. The source, emitted module, expected value and checked limits matched across all four builds for 7 programs. Constructor time includes engine creation, compilation, instantiation and initial state capture. The full call times checkout, execution and release. It excludes interpreter startup and construction of the outer pool object. All columns use microseconds.

| Variant | First constructor | First full call | Next three constructors | Typical constructor | Warm call |
| --- | ---: | ---: | ---: | ---: | ---: |
| `widthpy` | 2689.38 | 3071.19 | 1275.25 | 1220.87 | 248.31 |
| `privatepool` | 2416.40 | 2651.29 | 1269.00 | 1161.19 | 247.75 |
| `buckets` | 2444.04 | 2873.75 | 1010.60 | 877.02 | 242.92 |
| `workerpair` | 2234.85 | 2462.48 | 921.96 | 830.58 | 245.12 |

The median within-pair change was -10.66%. The first run included unusually long first constructors for widthpy and buckets (9.22 and 8.91 ms). All observations were retained. The next three new constructions of the same program were faster in 5 pairs, with a median paired change of +1.10%. The absolute time distributions can overlap because the programs differ. The first two columns show medians across ten processes. The third takes a median of the next three new constructions of the same program, then a median across processes. The final two use medians of per-program medians across 40 samples each. For `widthpy` and `privatepool`, median thread counts before the first call, after it and at the final observation were 1, 17, 17 and 1, 1, 1, respectively. Counts can include workers that have begun shutting down.

See the [first observation per process](fresh-processes.csv), [paired changes](paired-starts.csv), [program summaries](sdk.csv) and [raw input hashes](sdk-pins.csv).

## Applying both changes

Adding this change to `buckets` changed counter compilation from 176.22 to 180.52 µs (+2.44%, unclear). The first constructor was faster in 10 of 10 pairs and the median within-pair change was -9.38%. The combination passed 463 engine and VM checks and 4 compiler checks on macOS and 200 engine checks on each Linux guest. See [the paired control](combined.csv).

## Verification

The isolated branch starts from main. Its patch at `cf51a26650` was applied to the existing worker cap. The two reference builds `widthok` and `widthpy` have identical engine changes. The SDK used `widthpy` to keep the Python code constant. Only 3 Rust files differed from the measured reference in the engine. All matched byte for byte.

The engine and VM passed 462 native release checks with no ignored cases. These include the targeted suites. The separate compiler suite passed 3 checks. All 123 Python SDK checks passed on each of the reference, trial and combined builds. The combined build and SDK baseline each passed 62 world tests. Eight measurement-only tests were ignored on both. The arm64 and x86_64 Linux guests each passed 199 checks in 19 engine suites. Separate compiler tests ran only on macOS. The initial nightly formatter was unavailable. Stable rustfmt 1.11.0 passed on all 3 Rust files in this change. Three other files in the combined build failed the aggregate Rust formatting check. All 14 guest outputs matched. The two targeted suites ran 98 and 96 checks and overlapped on seven cases for a total of 187 distinct targeted checks.

| Area | Evidence and remaining checks |
| --- | --- |
| Memory | The compiler still creates and drops a private pool per module. An installed Rayon pool, a progress callback or a compiler callback preserves the original execution context. The driver reached sampled peaks of 226.86 MiB physical and 267.75 MiB RSS. The earlier cap reached 260.08 and 277.53 MiB. The system recorded 0 new page compressions and 0 swap-outs during these measurements. Across six processes, the median sampled peak was 33.47 MiB footprint and 42.34 MiB resident, compared with 36.06 MiB footprint and 44.92 MiB resident for the earlier cap. These are whole-process observations over all 19 inputs. No per-input peak or separate system compression count is available for this study. |
| Isolation | Borrowed work ends before the compiler drops the private pool. No new shared state, cache or fallback is introduced. Validation, trap metadata and the two ordered compilations are unchanged. In an isolated process the embedder could configure Rayon after compilation. A nested progress callback retained the caller, aborted and retried. A metered program with a dynamic import trapped on zero fuel and returned 42 after refueling. A two-worker caller stayed in its own pool. |
| Sandbox boundary | The patch adds no unsafe operations or permissions. Existing access checks stay in force. Invalid Wasm was rejected. A runtime division by zero raised the expected trap before a successful retry. |
| Platforms | Native execution and timing used macOS arm64. The arm64 and x86_64 Linux guests each passed 199 checks in 19 engine suites. Separate compiler tests ran only on macOS. |
| Compilers | Only the native Cranelift backend changes. Cranelift passed. LLVM and Singlepass remain unverified. |
| Public API | No type or binary interface changes. Ordinary calls without callbacks use the private pool for import and call shims, so tuning the global Rayon pool no longer controls these stages outside an installed pool. The Rust release checks passed. Separate C API and WASIX checks remain outstanding. |
| Rollback | This isolated branch starts from 2cff8de29a. There is no persistent state to migrate. The complete source and test diff applied in reverse using git apply --reverse --check. No rollback was executed. |

Run `bash records/ENG-06f/reproduce.sh` with the frozen bundle. The `--check-inputs` flag verifies inputs without timing. Stage a local rollback with `git revert --no-commit 2cff8de29af3993493ab646fd029f4b62b29ae37..HEAD`. After a merge, use `git revert -m 1 <merge_sha>`.
