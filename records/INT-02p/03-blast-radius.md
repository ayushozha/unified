# INT-02p · Literal text and indexing

Local experiment only. Merge approval remains false. The default interpreter and its checkout protocol are unchanged.

## Scope and risk

- **Memory** · Each fresh page holds at most 16,384 Unicode code points. A prior string can still exhaust the single-message limit after JSON escaping. Read code points from snapshots and test repetition counts, negative and oversized indexes, projected state, exact capacity and a larger later transfer.
- **Determinism** · The successful feed publishes the exact string and scalar globals together. A trap discards the guest and the ordinary interpreter owns the original feed. Check combining marks, multibyte characters, repeated checkouts, prior scalar updates, invalid indexes and partial assignments.
- **Sandbox** · Only string tokens may use non-ASCII text. Literal bytes become escaped UTF-32 data, never Wasm syntax. Index loads, copies and arithmetic run under fuel with a fixed page. Exercise escaped text, malformed surrogates, builtin shadowing, overflow, exhausted fuel and oversized state.
- **Platforms** · The Python adapter experiment was run on macOS arm64. The same Python checkout and transfer cases remain unverified on Linux x86_64 and Linux arm64.
- **Compiler tiers** · Measurements use the archived native extension on macOS. Separate LLVM and Singlepass execution of this adapter change remains unverified.
- **API and ABI** · This isolated branch changes the opt-in Python adapter. The default WASIX path and the public checkout, engine and wire contracts are unchanged. The two measured Python manifests differ only in _numeric.py and compiled.py. Their native extension hashes match.
- **Latency** · The first checkout per source includes compilation. Repeats won on six controls but total time through 13 uses stayed higher for some short jobs. A later unsupported operation starts the interpreter. Check alternating process orders and retained 16-session snapshots before and after a slice.
- **Reversal** · A reversal removes this local capability and restores delegation to WASIX without persistent data changes. The binary diff from 2d6c1d82 through 716cf87b passed git apply --reverse --check.

## Verification

- The measured text overlay passed all 103 compiler tests and the earlier numeric, list and Unicode checks.
- The style-only recheck passed 103 compiler tests plus 600 numeric, 3,073 list and 792 text checks. Of the text checks, 773 used Wasm and 19 used WASIX.
- The separate SDK run passed 131 tests, including overlapping compiler coverage. All nine FastMCP compatibility checks passed.
- The formatting update preserved the parsed source and test syntax.
- Regenerating the index covered 92 crates and 845,164 Rust lines. All 94 files matched the tracked index byte for byte.

## First use and later checkouts

The baseline is the installed list-enabled build. The measured candidate adds Unicode support at 92039428. The subsequent formatting change at d97a240c was verified separately. These six additional controls are separate from the original benchmark. All six repeated medians were lower than the baseline and both Monty versions. Against each Monty version first use produced four losses and two unclear outcomes.

Each cell gives the first and repeated median in microseconds, in that order. Eight processes per implementation alternated runtime and case order. Each source used one first checkout in an existing pool, then twelve checkouts with changing inputs. Timing includes checkout, a single feed and close. Pool construction is excluded. The first source in a process can still incur worker setup. The first-use distribution has only eight observations per source. Repeats have 96.

| Control | Baseline | Candidate | Monty 1.7.0 | Monty 1.8.0b.4 |
|---|---:|---:|---:|---:|
| reverse_ascii | 648,232.15 / 51,787.50 | 3,373.27 / 74.12 | 1,707.73 / 325.02 | 1,855.94 / 330.25 |
| multilingual_stride | 48,288.33 / 48,254.06 | 2,529.79 / 68.83 | 448.06 / 335.44 | 239.48 / 189.04 |
| mirrored_indices | 55,891.60 / 56,839.73 | 2,407.31 / 128.75 | 1,550.12 / 1,422.29 | 941.71 / 861.58 |
| small_offset | 47,076.33 / 46,186.96 | 1,660.48 / 20.58 | 80.52 / 68.71 | 85.44 / 69.46 |
| variable_copy | 48,115.08 / 47,055.81 | 1,695.65 / 21.96 | 88.90 / 71.44 | 103.02 / 73.21 |
| changing_modulus | 647,554.54 / 51,838.48 | 3,604.12 / 72.04 | 1,772.42 / 279.15 | 1,909.15 / 316.88 |

## Cumulative time including compilation

For each measured prefix, sum the checkout times within each process and take the median of those eight sums. Total columns use 13 checkouts and are in milliseconds. The lead begins at the earliest checkout count with a lower cumulative median through every remaining measured prefix. An em dash means the candidate still took longer at checkout 13. This descriptive comparison depends on these inputs and their order. It does not predict unmeasured counts or fresh-process startup.

| Control | Candidate ms | 1.7.0 ms | 1.8.0b.4 ms | Lead vs 1.7.0 | Lead vs 1.8.0b.4 |
|---|---:|---:|---:|---:|---:|
| reverse_ascii | 4.249 | 5.775 | 5.781 | 8 | 8 |
| multilingual_stride | 3.385 | 4.449 | 2.433 | 10 | — |
| mirrored_indices | 3.941 | 17.356 | 10.335 | 2 | 4 |
| small_offset | 1.919 | 0.931 | 0.959 | — | — |
| variable_copy | 1.965 | 0.989 | 1.026 | — | — |
| changing_modulus | 4.493 | 5.315 | 5.754 | 9 | 8 |

## Sixteen live checkouts

The separate memory study ran the unchanged original program in each live checkout. Four alternating rounds measured the driver and all live children after the source and again after a later operation requiring WASIX. Entries show the median physical footprint and RSS in MiB. A snapshot cannot identify the peak. Shared pages can count more than once. Feed and later-operation times are pooled medians across 64 calls, in microseconds. Checkout acquisition is separate. These figures answer a different question from a first use of the source in an existing pool.

| Program | Runtime | Feed µs | Physical / RSS | Later call µs | Later physical / RSS |
|---|---:|---:|---:|---:|---:|
| string_end_access_unicode | Baseline | 56,614.67 | 656.35 / 863.95 | 102.00 | 656.35 / 863.95 |
| string_end_access_unicode | Candidate | 235.02 | 25.70 / 48.38 | 42,481.60 | 655.71 / 859.98 |
| string_end_access_unicode | Monty 1.7.0 | 1,073.15 | 61.30 / 143.51 | 80.94 | 61.58 / 144.78 |
| string_end_access_unicode | Monty 1.8.0b.4 | 1,143.33 | 62.12 / 147.08 | 84.08 | 62.81 / 149.53 |
| string_random_access_ascii | Baseline | 59,410.19 | 657.92 / 862.16 | 121.04 | 657.92 / 862.16 |
| string_random_access_ascii | Candidate | 243.12 | 25.78 / 48.45 | 41,990.54 | 658.90 / 869.88 |
| string_random_access_ascii | Monty 1.7.0 | 1,203.85 | 61.13 / 142.59 | 83.31 | 61.53 / 144.24 |
| string_random_access_ascii | Monty 1.8.0b.4 | 1,279.98 | 62.07 / 146.03 | 81.71 | 62.79 / 148.25 |

Reading the saved scalar stayed on the compiled path. A subsequent slice started the ordinary Python interpreter in every compiled checkout. The initial footprint advantage disappeared at that transition.

During the density study, macOS reported 0 new compressions, 1,795 decompressions, 0 swap-ins and 0 swap-outs. Changes in pages stored and occupied by the compressor were -1,803 and -811. These system-wide counters use 16,384-byte pages and cannot be assigned to one workload.

The local replay script checks source and manifest hashes and creates a new output directory alongside the archive. The JSON record retains source digests, individual cumulative medians, upper percentiles, throughput and exact input identities.

## Original matched programs

The original suite scores 51 matched cases per version across seven session tests, 41 programs and three mounted-file cases. The table below uses unchanged source from the program comparison. Two processes reversed the source order. After an assertion precheck in an open pool, each source ran once and then five more times. Each timed call includes a checkout, feed and close. The scored median includes all 12 observations. Both upper percentiles are the largest observation at this sample size. First-use and accumulated medians use only two processes. They describe these runs, excluding process launch and pool creation.

| SDK build | Monty 1.7.0 wins / losses / unclear | Monty 1.8.0b.4 wins / losses / unclear |
|---|---:|---:|
| state | 8 / 42 / 1 | 8 / 43 / 0 |
| text | 10 / 40 / 1 | 10 / 41 / 0 |

Here state is the earlier SDK and text is the isolated change at 92039428.

| Program | Build | First µs | Later µs | Scored µs | p95 and p99 µs | Six checkouts ms |
|---|---|---:|---:|---:|---:|---:|
| string_end_access_unicode | state | 66,580.81 | 66,664.48 | 66,660.40 | 67,473.21 | 398.719 |
| string_end_access_unicode | text | 2,856.04 | 236.69 | 238.83 | 2,905.33 | 4.060 |
| string_end_access_unicode | monty17 | 949.06 | 926.79 | 935.19 | 1,042.54 | 5.646 |
| string_end_access_unicode | monty18 | 1,018.71 | 998.88 | 1,002.35 | 1,034.79 | 5.982 |
| string_random_access_ascii | state | 68,974.58 | 69,912.25 | 69,702.31 | 71,439.08 | 418.442 |
| string_random_access_ascii | text | 3,268.33 | 252.56 | 259.42 | 3,535.88 | 4.549 |
| string_random_access_ascii | monty17 | 1,185.48 | 1,031.94 | 1,035.17 | 1,307.79 | 6.332 |
| string_random_access_ascii | monty18 | 1,281.65 | 1,104.27 | 1,104.27 | 1,484.08 | 6.829 |

The table shows the earliest checkout count at which the cumulative median became lower and stayed lower through checkout six. An em dash means no sustained lead was observed. The separate held-out workloads use different sources and inputs.

| Program | SDK | vs 1.7.0 | vs 1.8.0b.4 |
|---|---|---:|---:|
| string_end_access_unicode | text | 4 | 4 |
| string_random_access_ascii | text | 4 | 4 |

This supplement is derived from archived runs. The replay script covers the separate controls and density study. Archived raw samples, manifest differences and comparison report hashes are included in the experiment record.

## Reversal

From the isolated worktree the following command stages the reverse diff.

```sh
git diff --binary 2d6c1d82 HEAD | git apply --reverse --index
```
