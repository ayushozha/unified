# RT-01g · Impact and verification

## Measured result

Comparing exact function signatures by reference cut setup time by 18.86%, 20.13% and 19.47% against main at 10, 100 and 1,000 imports. The isolated change took 8.68% and 1.30% longer than alpha 5 at 10 and 1,000 imports. The 100-import result was inconclusive. The 1,000-import p99 batch average was 411.38 µs.

The isolated build at `601f61e4fa` recorded 3 wins, 0 losses and 0 inconclusive cases against main `2cff8de29a`. Against Wasmer Engine 8 alpha 5 at `073cda1724` it recorded 0 wins, 2 losses and 1 inconclusive cases. The two process orders must agree and the confidence intervals must be disjoint to call a win or a loss.

The primary case had p50, p95 and p99 batch averages of 357837.470, 368349.299 and 411376.136 ns. Main measured 446546.332, 453579.917 and 457915.802 ns. These are averages within Criterion batches. They cannot resolve the tail of individual calls. The [comparisons](comparisons.csv), [batch measurements](batches.csv) and [sampled process memory](process-memory.csv) include both orders.

## Combined build

Together, RT-01f and RT-01g reduced setup time by 44.17%, 48.96% and 47.40% against main and by 25.22%, 36.87% and 33.84% against alpha 5. These figures belong to the combined build only. The combined release suite passed 90 tests.

The [equal-work check](fixed-volume-context.csv) ran four processes per build. Each created and dropped 100,000 instances with ten imports while keeping a single store open. Median batch time per instance was 4.586 µs on main, 2.430 µs with both changes and 3.418 µs on alpha 5. The replay script runs this check separately with `tools/link_volume.py`. It measures the combined changes only.

Before the store closed, median physical footprint and resident memory were 5.24 and 13.83 MiB on main, 5.34 and 13.85 MiB with both changes, and 122.61 and 131.14 MiB on alpha 5. No additional system compression was observed. After closing the store, alpha 5's physical footprint fell to 9.42 MiB while resident memory stayed at 131.19 MiB.

This memory advantage predates both patches. Alpha 5 retains instances until the store closes, as documented in [its module implementation](https://github.com/wasmerio/wasmer-engine/blob/073cda172436825f980e22821117ce7f2299ee22/lib/engine/src/backend/sys/entities/module.rs#L217-L226). On main, dropping the final tracked handle queues reclamation. Before another instance is allocated, [the compiler](../../vendor/wasmer-engine/lib/compiler/src/engine/artifact.rs#L835) asks the store to reclaim eligible instances. [The arena](../../vendor/wasmer-engine/lib/vm/src/store.rs#L417-L438) can reuse their slots.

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
