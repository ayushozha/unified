# INT-02s · Conditional text updates

Local experiment only. Merge approval remains false. The default interpreter and its checkout protocol are unchanged.

## Scope and risk

- **Memory** · The original one-page capacity and combined request limit still apply. There are at most 192 generated character stores before counting dynamic loop iterations. Read all stored code points in a fresh world. Check precise capacity, an overrun, a large escaped result and subsequent state.
- **Determinism** · A branch can only update names already assigned in the feed. An append takes its index from the old length. Only successful guest updates reach the checkout. Verify both outcomes, nested conditions, skipped errors, partial writes after a real error, an unbound variable and later WASIX transfer.
- **Sandbox** · Checked arithmetic supplies each condition. Literal code points are numeric constants. All conditional writes and dynamic indexing share the existing fuel and bounds checks. Exercise escaped literals, surrogates, shadowed builtins, once-only external effects, overflow and exhausted fuel.
- **Platforms** · The Python adapter experiment was run on macOS arm64. The same Python checkout and transfer cases remain unverified on Linux x86_64 and Linux arm64.
- **Compiler tiers** · Measurements use the archived native extension on macOS. Separate LLVM and Singlepass execution of this adapter change remains unverified.
- **API and ABI** · This isolated branch changes the opt-in Python adapter. The default WASIX path and the public checkout, engine and wire contracts are unchanged. The two measured Python manifests differ only in _numeric.py. Their native extension hashes match. The combined candidate includes both the conditional text and temporary dictionary changes.
- **Latency** · The combined build won all four repeat comparisons. Among these controls only the growing-index case recovered its initial cost by checkout 13. A later unsupported operation starts the interpreter. Compare first and repeated checkouts in an open pool. Inspect memory before and after the additional unsupported operation.
- **Reversal** · A reversal removes this local capability and restores delegation to WASIX without persistent data changes. The binary diff from d97a240c through 4375c494 passed git apply --reverse --check.

## Verification

- The isolated SDK passed 113 compiler tests plus 600 numeric checks, 3,073 list checks and 792 Unicode checks.
- The standalone candidate passed 1,032 checks, including the 512 nested branch results, 512 retained-state comparisons and eight later transfers.
- The combined SDK passed 123 compiler tests and the same earlier numeric, list and Unicode checks.
- The combined rerun passed 2,128 checks across both families. These overlap the independent checks.
- The separate SDK run passed 131 tests, including overlapping compiler coverage. All nine FastMCP compatibility checks passed.
- The changed Python source and new test passed Ruff 0.17.8 at width 110.
- Regenerating the index covered 92 crates and 845,164 Rust lines. All 94 files matched the tracked index byte for byte.

## First use and later checkouts

The baseline uses the formatted Unicode adapter at d97a240c. The measured candidate includes both 37d69848 and ddcd463c. The following four conditional text controls are one family in the eight-workload combined run. They do not add points to the original suite. These timings include both changes. All four repeated medians were lower than the baseline and both Monty versions. Against each Monty version first use produced three losses and one unclear outcome.

Each cell gives the first and repeated median in microseconds, in that order. Eight processes per implementation alternated runtime and case order. Each source used one first checkout in an existing pool, then twelve checkouts with changing inputs. Timing includes checkout, a single feed and close. Pool construction is excluded. The first source in a process can still incur worker setup. The first-use distribution has only eight observations per source. Repeats have 96.

| Control | Baseline | Candidate | Monty 1.7.0 | Monty 1.8.0b.4 |
|---|---:|---:|---:|---:|
| s_reverse_filter | 641,971.06 / 47,032.75 | 3,458.83 / 22.19 | 1,437.52 / 96.94 | 1,485.27 / 99.79 |
| s_two_way | 47,664.15 / 47,507.87 | 2,577.29 / 31.58 | 149.15 / 178.85 | 159.06 / 199.92 |
| s_growing_index | 46,580.27 / 47,954.33 | 2,011.71 / 34.42 | 155.46 / 238.79 | 163.40 / 253.31 |
| s_three_way | 47,786.67 / 47,234.29 | 2,671.94 / 26.94 | 125.42 / 114.35 | 123.88 / 115.54 |

## Cumulative time including compilation

For each measured prefix, sum the checkout times within each process and take the median of those eight sums. Total columns use 13 checkouts and are in milliseconds. The lead begins at the earliest checkout count with a lower cumulative median through every remaining measured prefix. An em dash means the candidate still took longer at checkout 13. This descriptive comparison depends on these inputs and their order. It does not predict unmeasured counts or fresh-process startup.

| Control | Candidate ms | 1.7.0 ms | 1.8.0b.4 ms | Lead vs 1.7.0 | Lead vs 1.8.0b.4 |
|---|---:|---:|---:|---:|---:|
| s_reverse_filter | 3.752 | 2.662 | 2.869 | — | — |
| s_two_way | 2.946 | 2.472 | 2.664 | — | — |
| s_growing_index | 2.448 | 3.038 | 3.273 | 11 | 10 |
| s_three_way | 3.058 | 1.473 | 1.525 | — | — |

## Sixteen live checkouts

The separate memory study ran the unchanged original program in each live checkout. Four alternating rounds measured the driver and all live children after the source and again after a later operation requiring WASIX. Entries show the median physical footprint and RSS in MiB. A snapshot cannot identify the peak. Shared pages can count more than once. Feed and later-operation times are pooled medians across 64 calls, in microseconds. Checkout acquisition is separate. These figures answer a different question from a first use of the source in an existing pool.

| Program | Runtime | Feed µs | Physical / RSS | Later call µs | Later physical / RSS |
|---|---:|---:|---:|---:|---:|
| loop_mod_13 | Baseline | 42,960.23 | 651.14 / 858.12 | 115.54 | 651.14 / 858.12 |
| loop_mod_13 | Candidate | 21.88 | 25.25 / 47.88 | 41,444.96 | 657.47 / 869.05 |
| loop_mod_13 | Monty 1.7.0 | 281.83 | 59.79 / 139.47 | 72.12 | 59.93 / 141.36 |
| loop_mod_13 | Monty 1.8.0b.4 | 293.38 | 61.45 / 144.91 | 76.40 | 62.09 / 147.32 |

Reading the final loop variable stayed on the compiled path. Slicing the saved string started the ordinary Python interpreter in every compiled checkout. Monty used its default settings. The initial footprint advantage disappeared at that transition.

During the density study, macOS reported 0 new compressions, 97 decompressions, 0 swap-ins and 0 swap-outs. Changes in pages stored and occupied by the compressor were -96 and -63. These system-wide counters use 16,384-byte pages and cannot be assigned to one workload.

The local replay script checks source and manifest hashes and creates a new output directory alongside the archive. The JSON record retains source digests, individual cumulative medians, upper percentiles, throughput and exact input identities.

## Original matched programs

The original suite scores 51 matched cases per version across seven session tests, 41 programs and three mounted-file cases. The table below uses unchanged source from the program comparison. Two processes reversed the source order. After an assertion precheck in an open pool, each source ran once and then five more times. Each timed call includes a checkout, feed and close. The scored median includes all 12 observations. Both upper percentiles are the largest observation at this sample size. First-use and accumulated medians use only two processes. They describe these runs, excluding process launch and pool creation.

| SDK build | Monty 1.7.0 wins / losses / unclear | Monty 1.8.0b.4 wins / losses / unclear |
|---|---:|---:|
| formatted | 10 / 40 / 1 | 10 / 41 / 0 |
| strings | 11 / 39 / 1 | 11 / 40 / 0 |
| language | 12 / 38 / 1 | 12 / 39 / 0 |

Here formatted is the earlier SDK and strings is the isolated change at 37d69848. The combined run is labeled language.

| Program | Build | First µs | Later µs | Scored µs | p95 and p99 µs | Six checkouts ms |
|---|---|---:|---:|---:|---:|---:|
| loop_mod_13 | formatted | 53,358.52 | 52,543.85 | 52,573.54 | 53,815.12 | 315.325 |
| loop_mod_13 | strings | 2,916.71 | 31.00 | 31.38 | 3,102.04 | 3.085 |
| loop_mod_13 | language | 2,917.25 | 29.65 | 32.21 | 3,376.62 | 3.083 |
| loop_mod_13 | monty17 | 167.17 | 119.06 | 119.98 | 167.96 | 0.766 |
| loop_mod_13 | monty18 | 151.06 | 120.69 | 129.00 | 161.46 | 0.761 |

The table shows the earliest checkout count at which the cumulative median became lower and stayed lower through checkout six. An em dash means no sustained lead was observed. The separate held-out workloads use different sources and inputs.

| Program | SDK | vs 1.7.0 | vs 1.8.0b.4 |
|---|---|---:|---:|
| loop_mod_13 | strings | — | — |
| loop_mod_13 | language | — | — |

This supplement is derived from archived runs. The replay script covers the separate controls and density study. Archived raw samples, manifest differences and comparison report hashes are included in the experiment record.

## Reversal

From the isolated worktree the following command stages the reverse diff.

```sh
git diff --binary d97a240c HEAD | git apply --reverse --index
```
