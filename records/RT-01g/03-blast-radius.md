# RT-01g · Impact and verification

## Measured result

Comparing exact function signatures by reference cut setup time by 18.86%, 20.13% and 19.47% against main at 10, 100 and 1,000 imports. The isolated change took 8.68% and 1.30% longer than alpha 5 at 10 and 1,000 imports. The 100-import result was inconclusive. The 1,000-import p99 batch average was 411.38 µs.

The isolated build at `601f61e4fa` recorded 3 wins, 0 losses and 0 inconclusive cases against main `2cff8de29a`. Against Wasmer Engine 8 alpha 5 at `073cda1724` it recorded 0 wins, 2 losses and 1 inconclusive cases. The two process orders must agree and the confidence intervals must be disjoint to call a win or a loss.

The primary case had p50, p95 and p99 batch averages of 357837.470, 368349.299 and 411376.136 ns. Main measured 446546.332, 453579.917 and 457915.802 ns. These are averages within Criterion batches. They cannot resolve the tail of individual calls. The [comparisons](comparisons.csv), [batch measurements](batches.csv) and [sampled process memory](process-memory.csv) include both orders.

## Combined build

Together, RT-01f and RT-01g reduced setup time by 44.17%, 48.96% and 47.40% against main and by 25.22%, 36.87% and 33.84% against alpha 5. These figures belong to the combined build only. The combined release suite passed 90 tests.

At 100,000 instances with ten imports each, median memory before dropping the store was 5.24 MiB physical and 13.83 MiB RSS on main, 5.34 and 13.85 MiB with both changes, and 122.61 and 131.14 MiB on alpha 5. The lower memory use already existed on main. The four-run fixed-volume experiment observed no additional system compression. Only the separate fixed-volume file contains those results. The equal-volume measurement is in [fixed-volume-context.csv](fixed-volume-context.csv). The reproduction script also runs `tools/link_volume.py` for this check. This context was measured separately from the focused driver. It does not measure either patch in isolation.

## Impact review

| Area | Evidence and remaining checks |
| --- | --- |
| Memory | Signatures are borrowed only for comparison. Error payloads stay owned and no borrowed signature is retained during trampoline installation. The primary driver peaked at sampled values of 62.03 MiB physical and 71.55 MiB RSS. Main reached 58.09 and 67.58 MiB. The focused measurements did not track system compression. |
| Isolation | The compiler compares all parameters and results. The original typed error path handles mismatches and other extern kinds. The module still checks store identity. Fourteen guest results matched byte for byte. |
| Sandbox boundaries | A mismatch in a parameter, result, kind or missing function must stop linking before any trampoline is installed. Three additional tests passed. The [experiment record](02-experiment-and-benchmark.json) names them. |
| Platforms | Only macOS arm64 ran. Linux arm64 and x86_64 remain unverified. |
| Compilers | Only Cranelift ran the import benchmark. LLVM and Singlepass import workloads remain untested. |
| Interfaces | The compiler resolver changes a private helper. Import errors, trampoline representation, serialized modules and public signatures are unchanged. C API and WASIX runs remain outstanding. |
| Latency | The combined experiment must stay distinct from this branch. Point estimates and batch percentiles use different aggregation. |
| Rollback | The reverse patch check passed on the measured code and tests. No rollback ran. On this dedicated branch, stage a reversal with `git revert --no-commit 2cff8de29af3993493ab646fd029f4b62b29ae37..HEAD`. After a merge, use `git revert -m 1 <merge-commit>`. |

## Reproduction

Run `bash records/RT-01g/reproduce.sh` on the measurement Mac with its frozen binary bundle. Set `UNIFIED_PERF_ROOT` if the bundle moved. Use `--check-inputs` to check provenance without timing. A timing run writes fresh results beside the bundle. The runner checks the executable hashes before starting each process.

The experiment verdict concerns its stated target against main. Merge approval remains withheld pending the open checks.
