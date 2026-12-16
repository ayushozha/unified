# CHK-10a · Measure recursive restoration and the cost of live fitted branches

## Existing evidence

Private main 81d8d91 has a recursive search in `benchmarks/omniworld/engine/src/main.rs` at depths 1, 2, 4 and 8 on the original trading environment. The gap audit already credits CHK-10 for that feature. The frontier design separately requires every parent to recover its exact state at depths 8, 12 and 16 with a real fitted Python stack. The local `engine/src/chronolab.rs::native_settlements` checks one generation. The 4,096-world study in `live_load` uses a much lighter interpreter. Its memory numbers cannot estimate a model branch. No corresponding private PR or Linear ticket covered this study.

## Design and evidence

Use the same `ThreadWorldPool::snapshot_multi_instance`, `fork_multi_instance_world` and `rewind_multi_instance` on a single owning thread. Keep all ancestors alive. Every step writes a branch-local file, pushes a new SQL savepoint and journal row, advances the generator and fits a batch. Compare SHA-256 digests of public state at every parent and restored depth. Execute the next update again to check the suspended generator and SQL savepoint. Explicitly test divergent paths.

Use a separate fan-out test to sample both resident and physical memory at increasing live counts before and after mutation. Keep every child reachable through each sample and check all retained states. Report the measured range even if a pressure guard stops the experiment, record host compression and swap activity and never extrapolate a saturation value. Time clean and dirty restorations separately on this same workload, including exact result comparisons outside timing. This extends the validation harness only. No guest binary patch, serving default, compiler setting or performance claim about a competing runtime belongs here.
