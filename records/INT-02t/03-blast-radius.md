# INT-02t · Temporary integer dictionary counts

Local experiment only. Merge approval remains false. The default interpreter and its checkout protocol are unchanged.

## Scope and risk

- **Memory** · A private fixed 2 MiB region holds 65,536 occupied flags, keys and values. Probes stop after a complete cycle or fuel exhaustion. Heavy collisions can cause earlier fallback. Read all active and unused cells from fresh snapshots. Check last-write replacement, collisions, exact capacity, a missing key in a full table and a match in a full table.
- **Determinism** · Bounds read the enclosing names. Only the key and value see the private target. A fresh table belongs to each feed. The dictionary cannot escape into later operations. Verify signed keys, the outer variable, first and later results, failed assertions, zero trips, callback order and ordinary WASIX transfer.
- **Sandbox** · Only checked signed integers enter the generated table. Every key and value runs inside the import-free guest, including on a duplicate. The table never calls user methods. Exercise errors in repeated values, overflow, division by zero, invalid inputs, shadowed builtins and exhausted fuel.
- **Platforms** · The Python adapter experiment was run on macOS arm64. The same Python checkout and transfer cases remain unverified on Linux x86_64 and Linux arm64.
- **Compiler tiers** · Measurements use the archived native extension on macOS. Separate LLVM and Singlepass execution of this adapter change remains unverified.
- **API and ABI** · This isolated branch changes the opt-in Python adapter. The default WASIX path and the public checkout, engine and wire contracts are unchanged. The two measured Python manifests differ only in _numeric.py. Their native extension hashes match. The combined candidate includes both the conditional text and temporary dictionary changes.
- **Latency** · The combined build won all four repeat comparisons. No dictionary control recovered the initial cost by checkout 13. A later unsupported operation starts the interpreter. Compare first and repeated checkouts in an open pool. Inspect memory before and after the additional unsupported operation.
- **Reversal** · A reversal removes this local capability and restores delegation to WASIX without persistent data changes. The binary diff from d97a240c through 31a864bd passed git apply --reverse --check.

## Verification

- The isolated SDK passed 113 compiler tests plus 600 numeric checks, 3,073 list checks and 792 Unicode checks.
- The standalone candidate passed 1,096 checks, including 512 counts, 512 outer-name comparisons, eight transfers and 64 full table snapshots.
- The combined SDK passed 123 compiler tests and the same earlier numeric, list and Unicode checks.
- The combined rerun passed 2,128 checks across both families. These overlap the independent checks.
- The separate SDK run passed 131 tests, including overlapping compiler coverage. All nine FastMCP compatibility checks passed.
- The changed Python source and new test passed Ruff 0.17.8 at width 110.
- Regenerating the index covered 92 crates and 845,164 Rust lines. All 94 files matched the tracked index byte for byte.

## First use and later checkouts

The baseline uses the formatted Unicode adapter at d97a240c. The measured candidate includes both 37d69848 and ddcd463c. The following four dictionary controls are one family in the eight-workload combined run. They do not add points to the original suite. These timings include both changes. All four repeated medians were lower than the baseline and both Monty versions. Against each Monty version first use produced three losses and one unclear outcome.

Each cell gives the first and repeated median in microseconds, in that order. Eight processes per implementation alternated runtime and case order. Each source used one first checkout in an existing pool, then twelve checkouts with changing inputs. Timing includes checkout, a single feed and close. Pool construction is excluded. The first source in a process can still incur worker setup. The first-use distribution has only eight observations per source. Repeats have 96.

| Control | Baseline | Candidate | Monty 1.7.0 | Monty 1.8.0b.4 |
|---|---:|---:|---:|---:|
| d_signed_buckets | 47,702.40 / 47,397.25 | 2,087.88 / 25.67 | 107.42 / 102.98 | 101.79 / 105.27 |
| d_duplicates | 47,261.75 / 46,267.21 | 1,865.65 / 25.79 | 92.15 / 119.50 | 96.46 / 113.12 |
| d_wrap | 46,815.83 / 46,864.79 | 2,120.83 / 28.25 | 99.12 / 105.08 | 97.90 / 107.58 |
| d_reverse | 638,299.00 / 47,664.23 | 2,951.38 / 24.90 | 1,545.02 / 95.44 | 1,521.23 / 93.77 |

## Cumulative time including compilation

For each measured prefix, sum the checkout times within each process and take the median of those eight sums. Total columns use 13 checkouts and are in milliseconds. The lead begins at the earliest checkout count with a lower cumulative median through every remaining measured prefix. An em dash means the candidate still took longer at checkout 13. This descriptive comparison depends on these inputs and their order. It does not predict unmeasured counts or fresh-process startup.

| Control | Candidate ms | 1.7.0 ms | 1.8.0b.4 ms | Lead vs 1.7.0 | Lead vs 1.8.0b.4 |
|---|---:|---:|---:|---:|---:|
| d_signed_buckets | 2.388 | 1.406 | 1.378 | — | — |
| d_duplicates | 2.197 | 1.518 | 1.489 | — | — |
| d_wrap | 2.487 | 1.381 | 1.401 | — | — |
| d_reverse | 3.274 | 2.722 | 2.758 | — | — |

## Sixteen live checkouts

The separate memory study ran the unchanged original program in each live checkout. Four alternating rounds measured the driver and all live children after the source and again after a later operation requiring WASIX. Entries show the median physical footprint and RSS in MiB. A snapshot cannot identify the peak. Shared pages can count more than once. Feed and later-operation times are pooled medians across 64 calls, in microseconds. Checkout acquisition is separate. These figures answer a different question from a first use of the source in an existing pool.

| Program | Runtime | Feed µs | Physical / RSS | Later call µs | Later physical / RSS |
|---|---:|---:|---:|---:|---:|
| dict_comp | Baseline | 41,894.06 | 652.04 / 857.36 | 118.96 | 652.05 / 857.37 |
| dict_comp | Candidate | 22.21 | 25.20 / 47.80 | 41,868.79 | 658.29 / 859.38 |
| dict_comp | Monty 1.7.0 | 285.56 | 60.76 / 138.70 | 81.96 | 61.23 / 141.45 |
| dict_comp | Monty 1.8.0b.4 | 311.50 | 62.73 / 144.23 | 97.46 | 63.71 / 148.47 |

The next length calculation used another private table. Sorting a list started the ordinary Python interpreter in every compiled checkout. The initial footprint advantage disappeared at that transition.

During the density study, macOS reported 0 new compressions, 97 decompressions, 0 swap-ins and 0 swap-outs. Changes in pages stored and occupied by the compressor were -96 and -63. These system-wide counters use 16,384-byte pages and cannot be assigned to one workload.

The local replay script checks source and manifest hashes and creates a new output directory alongside the archive. The JSON record retains source digests, individual cumulative medians, upper percentiles, throughput and exact input identities.

## Original matched programs

The original suite scores 51 matched cases per version across seven session tests, 41 programs and three mounted-file cases. The table below uses unchanged source from the program comparison. Two processes reversed the source order. After an assertion precheck in an open pool, each source ran once and then five more times. Each timed call includes a checkout, feed and close. The scored median includes all 12 observations. Both upper percentiles are the largest observation at this sample size. First-use and accumulated medians use only two processes. They describe these runs, excluding process launch and pool creation.

| SDK build | Monty 1.7.0 wins / losses / unclear | Monty 1.8.0b.4 wins / losses / unclear |
|---|---:|---:|
| formatted | 10 / 40 / 1 | 10 / 41 / 0 |
| maps | 10 / 39 / 2 | 10 / 40 / 1 |
| language | 12 / 38 / 1 | 12 / 39 / 0 |

Here formatted is the earlier SDK and maps is the isolated change at ddcd463c. The combined run is labeled language.

The isolated dictionary build won dict_comp. Its total wins stayed at ten because add_two moved from a win to unclear. The add_two median was 11.041 µs. A 78.625 µs follow-up widened the interval used by the scorer to 7.125–78.625 µs. That overlapped the 64.916–92.292 µs and 74.417–115.084 µs intervals for the two Monty versions. The combined build won add_two again. The samples do not establish a cause for the slower follow-up.

| Program | Build | First µs | Later µs | Scored µs | p95 and p99 µs | Six checkouts ms |
|---|---|---:|---:|---:|---:|---:|
| dict_comp | formatted | 52,097.67 | 51,777.96 | 51,943.52 | 54,439.38 | 312.293 |
| dict_comp | maps | 2,394.02 | 32.60 | 33.33 | 2,572.21 | 2.563 |
| dict_comp | language | 2,182.23 | 28.58 | 30.58 | 2,291.04 | 2.341 |
| dict_comp | monty17 | 133.29 | 113.08 | 114.52 | 136.62 | 0.710 |
| dict_comp | monty18 | 157.56 | 128.88 | 133.10 | 166.71 | 0.833 |

The table shows the earliest checkout count at which the cumulative median became lower and stayed lower through checkout six. An em dash means no sustained lead was observed. The separate held-out workloads use different sources and inputs.

| Program | SDK | vs 1.7.0 | vs 1.8.0b.4 |
|---|---|---:|---:|
| dict_comp | maps | — | — |
| dict_comp | language | — | — |

This supplement is derived from archived runs. The replay script covers the separate controls and density study. Archived raw samples, manifest differences and comparison report hashes are included in the experiment record.

## Reversal

From the isolated worktree the following command stages the reverse diff.

```sh
git diff --binary d97a240c HEAD | git apply --reverse --index
```
