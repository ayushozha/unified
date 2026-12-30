# ENG-06g · Impact and verification

## Results

Steady-state compilation of the counter module changed from 196.44 to 176.22 µs (-10.29%, win). The median first construction took 2,444.04 µs compared with 2,689.38 µs for the earlier cap. It was faster in 10 of 10 process pairs. The median bounds across different programs overlapped. The median across the six small benchmarks went from 204.25 to 183.53 µs. On 19 additional inputs there were 14 wins, 0 losses and 5 unclear results against the earlier worker cap. All six small benchmarks improved. Each of the 14 additional modules with a reduced worker limit compiled faster. Results for the five unchanged controls were inconclusive. Adding ENG-06f slowed four of the six small benchmarks.

The primary measurement is the counter module compared with the earlier worker cap in widthok. The other five labels, argon2, 19 additional inputs and SDK observations are separate checks. The primary verdict is PASS. Promotion remains blocked.

## Native compilation after warmup

Each benchmark iteration creates and drops a store and a module on an existing engine. The six small labels cover five distinct inputs. Argon2 changed from 11,576.89 to 11,445.16 µs (-1.14%, unclear). Wins and losses require disjoint confidence intervals in the same direction in both orders.

| Reference | Counter (µs) | Wins | Losses | Unclear |
| --- | ---: | ---: | ---: | ---: |
| Existing worker cap `53bc28d1d3` | 196.44 | 6 | 0 | 1 |
| Wasmer Engine 8.0.0-alpha.5 `073cda1724` | 910.71 | 7 | 0 | 0 |
| Earlier combined parent `cd2d1fc40f` | 935.01 | 6 | 0 | 1 |

The first and third rows identify their binaries by hash. The alpha 5 row identifies the source revision. The counter module had p50, p95 and p99 batch averages of 174.85, 182.69, 186.02 µs, respectively. The earlier cap measured 196.19, 199.95, 203.05 µs. Individual compilation tails remain unmeasured. See [results](comparisons.csv), [batch measurements](batches.csv) and [process memory](process-memory.csv).

## Additional modules

Six alternating process pairs measured 14 compilations per module. Each process ran two warmups first. The 19 module hashes and outputs all matched. The first four rows compare `buckets` with `widthok`. The last row compares `workerpair` with `privatepool`.

| Inputs | Wins | Losses | Unclear |
| --- | ---: | ---: | ---: |
| bodies | 8 | 0 | 0 |
| wide | 3 | 0 | 0 |
| imports | 1 | 0 | 3 |
| signatures | 2 | 0 | 2 |
| Overall | 14 | 0 | 5 |
| Against alpha 5 | 14 | 0 | 5 |
| With the other trial applied | 13 | 0 | 6 |

Replaying the existing byte grouping on the pinned function bodies predicts fewer workers for 14 inputs, with 14 wins, 0 losses and 0 unclear results. Five controls stay at the same limit, with 0 wins, 0 losses and 5 unclear results. The estimates assume a 16-worker ceiling and the linker's default grouping. They do not count live threads. See the [stage counts](stage-counts.csv).

No holdout showed a confirmed slowdown against the earlier cap. Across six processes, the median sampled peak was 38.34 MiB footprint and 47.27 MiB resident, compared with 36.06 MiB footprint and 44.92 MiB resident for the earlier cap. These are whole-process observations over all 19 inputs. No per-input peak or separate system compression count is available for this study. See [individual cases](shapes.csv), [the combination](shapes-combined.csv) and [memory observations](shapes-memory.csv).

## First use from Python

Ten new processes per build rotated the first program. There were 5 distinct first programs across these starts. The source, emitted module, expected value and checked limits matched across all four builds for 7 programs. Constructor time includes engine creation, compilation, instantiation and initial state capture. The full call times checkout, execution and release. It excludes interpreter startup and construction of the outer pool object. All columns use microseconds.

| Variant | First constructor | First full call | Next three constructors | Typical constructor | Warm call |
| --- | ---: | ---: | ---: | ---: | ---: |
| `widthpy` | 2689.38 | 3071.19 | 1275.25 | 1220.87 | 248.31 |
| `buckets` | 2444.04 | 2873.75 | 1010.60 | 877.02 | 242.92 |
| `privatepool` | 2416.40 | 2651.29 | 1269.00 | 1161.19 | 247.75 |
| `workerpair` | 2234.85 | 2462.48 | 921.96 | 830.58 | 245.12 |

The median within-pair change was -9.03%. The first run included unusually long first constructors for widthpy and buckets (9.22 and 8.91 ms). All observations were retained. The next three new constructions of the same program were faster in 10 pairs, with a median paired change of -17.75%. The absolute time distributions can overlap because the programs differ. The first two columns show medians across ten processes. The third takes a median of the next three new constructions of the same program, then a median across processes. The final two use medians of per-program medians across 40 samples each. For `widthpy` and `buckets`, median thread counts before the first call, after it and at the final observation were 1, 17, 17 and 1, 17, 17, respectively. Counts can include workers that have begun shutting down.

See the [first observation per process](fresh-processes.csv), [paired changes](paired-starts.csv), [program summaries](sdk.csv) and [raw input hashes](sdk-pins.csv).

## Applying both changes

Adding this change to `privatepool` changed counter compilation from 201.07 to 180.52 µs (-10.22%, win). The first constructor was faster in 10 of 10 pairs and the median within-pair change was -8.49%. The combination passed 463 engine and VM checks and 4 compiler checks on macOS and 200 engine checks on each Linux guest. See [the paired control](combined.csv).

## Verification

The isolated branch starts from ENG-06e. Its patch at `a4ced5b42f` was applied to the existing worker cap. The two reference builds `widthok` and `widthpy` have identical engine changes. The SDK used `widthpy` to keep the Python code constant. Only 2 Rust files differed from the measured reference in the engine. All matched byte for byte.

The engine and VM passed 461 native release checks with no ignored cases. These include the targeted suites. The separate compiler suite passed 2 checks. All 123 Python SDK checks passed on each of the reference, trial and combined builds. The combined build and SDK baseline each passed 62 world tests. Eight measurement-only tests were ignored on both. The arm64 and x86_64 Linux guests each passed 198 checks in 19 engine suites. Separate compiler tests ran only on macOS. The initial nightly formatter was unavailable. Stable rustfmt 1.11.0 passed on all 2 Rust files in this change. Three other files in the combined build failed the aggregate Rust formatting check. All 14 guest outputs matched. The two targeted suites ran 98 and 96 checks and overlapped on seven cases for a total of 187 distinct targeted checks.

| Area | Evidence and remaining checks |
| --- | --- |
| Memory | The compiler still creates and drops one private pool per module. A metadata object makes the linker count positive even for an empty module. Arithmetic saturates before division and the configured worker limit still applies. The driver reached sampled peaks of 231.45 MiB physical and 277.23 MiB RSS. The earlier cap reached 260.08 and 277.53 MiB. The system recorded 0 new page compressions and 0 swap-outs during these measurements. Across six processes, the median sampled peak was 38.34 MiB footprint and 47.27 MiB resident, compared with 36.06 MiB footprint and 44.92 MiB resident for the earlier cap. These are whole-process observations over all 19 inputs. No per-input peak or separate system compression count is available for this study. |
| Isolation | Compilation reuses the original body buckets. No validation, cancellation, progress or trap metadata is removed. Earlier bucket creation can overlap source-map construction in memory. Tests checked a configured cap, empty and nonempty modules, repeated imports of one signature, aliased exports, the linker group boundary, an abort and retry, and exact callback counts. A single import function was registered under two names and both exports produced the expected answer. |
| Sandbox boundary | The patch adds no unsafe operations or permissions. Existing access checks stay in force. Invalid Wasm was rejected. A runtime division by zero raised the expected trap before a successful retry. |
| Platforms | Native execution and timing used macOS arm64. The arm64 and x86_64 Linux guests each passed 198 checks in 19 engine suites. Separate compiler tests ran only on macOS. |
| Compilers | Only the native Cranelift backend changes. Cranelift passed. LLVM and Singlepass remain unverified. |
| Public API | No type or binary interface changes. The private pool can have fewer workers than the configured limit. The linker estimate uses the pinned default grouping. High symbol counts or explicit linker settings may produce more groups. The Rust release checks passed. Separate C API and WASIX checks remain outstanding. |
| Rollback | This isolated branch starts from 9a417ddb93. There is no persistent state to migrate. The complete source and test diff applied in reverse using git apply --reverse --check. No rollback was executed. |

Run `bash records/ENG-06g/reproduce.sh` with the frozen bundle. The `--check-inputs` flag verifies inputs without timing. Stage a local rollback with `git revert --no-commit 9a417ddb931b84c210146c47009ed2c249afbb55..HEAD`. After a merge, use `git revert -m 1 <merge_sha>`.
