# RT-01f · Impact and verification

## Measured result

Borrowing import names cut setup time by 28.47%, 30.19% and 29.39% against main at 10, 100 and 1,000 imports. All three sizes beat alpha 5 by 4.19%, 13.66% and 11.18%. The highest sampled process footprint was 63.47 MiB against 58.09 MiB on main. Criterion adjusts the iteration count, so this difference cannot establish memory use per link.

The isolated build at `27bc66fa67` recorded 3 wins, 0 losses and 0 inconclusive cases against main `2cff8de29a`. Against Wasmer Engine 8 alpha 5 at `073cda1724` it recorded 3 wins, 0 losses and 0 inconclusive cases. The two process orders must agree and the confidence intervals must be disjoint to call a win or a loss.

The primary case had p50, p95 and p99 batch averages of 314788.366, 319681.585 and 322656.250 ns. Main measured 446546.332, 453579.917 and 457915.802 ns. These are averages within Criterion batches. They cannot resolve the tail of individual calls. The [comparisons](comparisons.csv), [batch measurements](batches.csv) and [sampled process memory](process-memory.csv) include both orders.

## Combined build

Together, RT-01f and RT-01g reduced setup time by 44.17%, 48.96% and 47.40% against main and by 25.22%, 36.87% and 33.84% against alpha 5. These figures belong to the combined build only. The combined release suite passed 90 tests.

At 100,000 instances with ten imports each, median memory before dropping the store was 5.24 MiB physical and 13.83 MiB RSS on main, 5.34 and 13.85 MiB with both changes, and 122.61 and 131.14 MiB on alpha 5. The lower memory use already existed on main. The four-run fixed-volume experiment observed no additional system compression. Only the separate fixed-volume file contains those results. The equal-volume measurement is in [fixed-volume-context.csv](fixed-volume-context.csv). The reproduction script also runs `tools/link_volume.py` for this check. This context was measured separately from the focused driver. It does not measure either patch in isolation.

## Impact review

| Area | Evidence and remaining checks |
| --- | --- |
| Memory | Owned names move into the map. The borrowed tuple lives only during lookup. No pointer or name escapes the map borrow. The primary driver peaked at sampled values of 63.47 MiB physical and 73.03 MiB RSS. Main reached 58.09 and 67.58 MiB. The focused measurements did not track system compression. |
| Isolation | Borrowed lookup keeps the existing key boundaries and map. The resolved function is still a tracked handle. Missing imports preserve the owned error details. Fourteen guest results matched byte for byte. |
| Sandbox boundaries | The lookup must hash both name components exactly as the owned key does. A missing field must return the first missing import and its full signature. Three additional tests passed. The [experiment record](02-experiment-and-benchmark.json) names them. |
| Platforms | Only macOS arm64 ran. Linux arm64 and x86_64 remain unverified. |
| Compilers | Only Cranelift ran the import benchmark. LLVM and Singlepass import workloads remain untested. |
| Interfaces | The public Imports methods and key ownership rules are unchanged. Native lookups borrow names. Other backends keep their own resolution paths. C API and WASIX runs remain outstanding. |
| Latency | The combined experiment must stay distinct from this branch. Point estimates and batch percentiles use different aggregation. |
| Rollback | The reverse patch check passed on the measured code and tests. No rollback ran. On this dedicated branch, stage a reversal with `git revert --no-commit 2cff8de29af3993493ab646fd029f4b62b29ae37..HEAD`. After a merge, use `git revert -m 1 <merge-commit>`. |

## Reproduction

Run `bash records/RT-01f/reproduce.sh` on the measurement Mac with its frozen binary bundle. Set `UNIFIED_PERF_ROOT` if the bundle moved. Use `--check-inputs` to check provenance without timing. A timing run writes fresh results beside the bundle. The runner checks the executable hashes before starting each process.

The experiment verdict concerns its stated target against main. Merge approval remains withheld pending the open checks.
