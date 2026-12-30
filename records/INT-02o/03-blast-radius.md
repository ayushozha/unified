# INT-02o · Bounded list sessions on macOS arm64

After eight sweeps of 32 active sessions, the experimental compiler used 23.34 MiB of physical memory and 45.73 MiB of RSS. The same native SDK with its earlier compiler used 995.25 and 1,204.99 MiB. Median time per append and full sum fell from 96.62 to 16.96 µs. This experiment covers one bounded list per feed. General Python code can still require an interpreter per session.

## Density

Each runtime first initialized and mutated a separate list. Six timed rounds then opened 32 independent sessions and completed 256 updates each. The runtime order reversed on alternate rounds. All 24 process runs returned the same digest. The candidate's driver changes only the expected backend name, checked against the original driver before measurement.

| Implementation | Processes | Physical MiB | RSS MiB | Update median µs | p95 µs | p99 µs | Updates per measured second |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Combined baseline | 1 | 995.25 | 1,204.99 | 96.62 | 186.81 | 251.13 | 8,964 |
| With INT-02o | 1 | 23.34 | 45.73 | 16.96 | 20.54 | 24.54 | 56,440 |
| Monty 1.7.0 | 33 | 97.09 | 237.66 | 63.69 | 97.21 | 108.00 | 14,573 |
| Monty 1.8.0b.4 | 33 | 97.88 | 244.45 | 64.55 | 101.35 | 117.44 | 14,419 |

These are the medians of per-round snapshots and percentiles. The snapshots include the host and child processes. Summed RSS can count shared pages repeatedly. The driver samples memory after the eighth sweep and does not establish the peak. Throughput divides 1,536 updates by their total measured time. It excludes checkout, teardown and verification.

System-wide compression counters showed zero new compressions, 523 decompressions and no swaps. Stored pages fell by 521 and occupied pages by 183. Each page was 16,384 bytes. These counters cannot attribute any change to a particular process.

## Six independent controls

Balance, length, floor division, remainder, snapshots and two reductions exercised distinct programs with varied inputs. Across four processes each case contributed 48 checkouts and 576 updates per runtime. All six checkout medians and six update medians favored INT-02o against each Monty version. Updates were 2.45–2.89× faster than Monty 1.7 and 2.48–2.89× faster than 1.8 beta 4. Their p95 and p99 times were lower in all six cases. These are separate controls outside the original program suite.

**First use remains slower.** The first checkout per case had a median of 1.02–2.19 ms on the candidate. Both Monty versions had lower first-use medians across all six cases, with only four samples per case. Checkout p95 was slower in all six cases against each version. Checkout p99 was slower in four cases against 1.7 and five against 1.8 beta 4. Warm median wins do not resolve these tails.

## Scope and confidence

The combined baseline and the candidate shared one native binary. The installed manifests differ only in `_numeric.py`, `_records.py` and `compiled.py`. The combined version of `compiled.py` retains the preexisting pool change. The initial comparison against the isolated file detected that difference. The overlay then verified the merged file against the baseline and branch with a three-way comparison.

All 90 compiler tests, 600 previous integer comparisons and 3,073 new feed checks passed. The latter included 3,067 Wasm replies and six deliberate WASIX fallbacks. The test suite covers exact capacity, invalid types, checked arithmetic, simultaneous checkouts, aliasing, failure after append, cancelled feeds and exhausted fuel.

Linux and alternate compiler checks remain open. Approval is false. The [experiment record](02-experiment-and-benchmark.json) includes per-case measurements, hashes and the local replay command. To stage reversal from this isolated branch, run `git diff --binary 7dcb2fcf HEAD | git apply --reverse --index`.
