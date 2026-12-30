# INT-02n · Lookup behavior in a live WASIX interpreter

The one-way candidate reduces median time by 34.4–36.6% on four controls that repeatedly resolve a builtin from an unbound global. Each control has 72 warm feeds in six processes. The other five comparisons were inconclusive. These tests isolate the lookup cost. They do not contribute to the Monty score.

| Control | Baseline median µs | Candidate median µs | Candidate p99 µs | Outcome |
| --- | ---: | ---: | ---: | --- |
| abs | 1,634.71 | 1,072.38 | 1,296.42 | Faster |
| len | 1,567.77 | 1,003.04 | 1,256.13 | Faster |
| max | 1,638.04 | 1,071.83 | 1,144.67 | Faster |
| int | 1,521.69 | 964.69 | 1,380.17 | Faster |
| Local alias | 803.92 | 767.00 | 1,018.67 | Unclear |
| No builtin | 754.50 | 768.19 | 879.71 | Unclear |
| Sort and sum | 200.04 | 204.54 | 278.54 | Unclear |
| Unused grant | 1,650.44 | 1,648.88 | 1,793.50 | Unclear |
| After grant | 1,637.63 | 1,634.69 | 1,849.71 | Unclear |

The native binary was identical across the combined baseline, the reversible trial and the one-way trial. Only the installed guest source differed. The reversible version added an audit event and took 3.94% longer on the no-builtin control. The one-way trial avoids reading function metadata and stops optimizing after the first external grant. Direct reflection can observe the missing private method before activation.

The nine candidate controls measured median physical footprints of 465.37–470.00 MiB and RSS of 674.64–678.19 MiB. These are live process snapshots. The control driver did not sample system compression or peaks. The [experiment record](02-experiment-and-benchmark.json) includes the baseline, distributions, measurement method, hashes and local replay command.

## Check against the full program suite

The independent 52-row comparison against the combined baseline found 18 faster standalone programs, one faster file case, 32 unclear comparisons and one slower compiled session case. The slower case changed from 5.292 to 5.416 µs. Its compiled backend does not run the modified guest lookup code, so this measurement alone cannot attribute the difference to the hook. The 18 standalone gains ranged from 1.19% to 25.02%.

There were 51 matched cases against each Monty release. Scope3 won eight against each, matching the prior combined candidate's win count. It lost 42 with one unclear result against 1.7.0 and lost 43 against 1.8 beta 4. Neither Monty wheel could import `gc` in the additional unmatched case. Improving the lookup cost did not add a Monty win here.

The combined build passed 52 checks. All 10 new lookup tests also passed on main. Linux and alternate compiler parity are unverified. Merge approval remains false.

To stage reversal in this isolated branch, run `git diff --binary 2cff8de2 HEAD | git apply --reverse --index`.
