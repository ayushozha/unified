# RT-01e · Impact and verification

## Measured result

A typed callback reading host state fell from 9.731 to 7.270 ns on the native stack and from 7.571 to 5.171 ns on the Wasm stack. Three other call paths regressed in both orders against main. Function add took 1.17% longer, typed calls without arguments took 1.13% longer and the basic static function took 2.10% longer. The native callback with host state still took 24.39% longer than alpha 5.

The isolated build at `7518b2b424` recorded 10 wins, 3 losses and 12 inconclusive cases against main `2cff8de29a`. Against Wasmer Engine 8 alpha 5 at `073cda1724` it recorded 0 wins, 19 losses and 6 inconclusive cases. The two process orders must agree and the confidence intervals must be disjoint to call a win or a loss.

The primary case had p50, p95 and p99 batch averages of 7.294, 7.406 and 7.555 ns. Main measured 9.706, 9.997 and 10.294 ns. These are averages within Criterion batches. They cannot resolve the tail of individual calls. The [comparisons](comparisons.csv), [batch measurements](batches.csv) and [sampled process memory](process-memory.csv) include both orders.

## Impact review

| Area | Evidence and remaining checks |
| --- | --- |
| Memory | An owned environment remains owned on async handoff and consuming conversion. The dynamic registration is shared during nested entry. The primary driver peaked at sampled values of 20.78 MiB physical and 30.61 MiB RSS. Main reached 21.00 and 30.83 MiB. The focused measurements did not track system compression. |
| Isolation | A registration is shared read-only. Store access still requires the active store context. An escaped handle takes its own tracked lease. Fourteen guest results matched byte for byte. |
| Sandbox boundaries | A nested callback must see the same live registration. Reborrows end before returning, and handles escaping a callback must retain a lease. Three additional tests passed. The [experiment record](02-experiment-and-benchmark.json) names them. |
| Platforms | Only macOS arm64 ran. Linux arm64 and x86_64 remain unverified. |
| Compilers | Cranelift and the LLVM host_guest workload ran. Singlepass remains untested. |
| Interfaces | The native function environment view uses private copy-on-write storage. Trampoline arguments remain pointers. No guest signature or exported Rust API changed. C API and WASIX runs remain outstanding. |
| Latency | This branch still has three regressions to investigate. Point estimates and batch percentiles use different aggregation. |
| Rollback | The reverse patch check passed on the measured code and tests. No rollback ran. On this dedicated branch, stage a reversal with `git revert --no-commit 2cff8de29af3993493ab646fd029f4b62b29ae37..HEAD`. After a merge, use `git revert -m 1 <merge-commit>`. |

## Reproduction

Run `bash records/RT-01e/reproduce.sh` on the measurement Mac with its frozen binary bundle. Set `UNIFIED_PERF_ROOT` if the bundle moved. Use `--check-inputs` to check provenance without timing. A timing run writes fresh results beside the bundle. The runner checks the executable hashes before starting each process.

The experiment verdict concerns its stated target against main. Merge approval remains withheld pending the open checks.
