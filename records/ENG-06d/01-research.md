# ENG-06d · Carry a loop's last stored value in a register

## Measured gap

Personal main 81d8d915 has no production or integration branch. Merged PRs 4 and 6 cover compiler priority and metering. The local engine has separate experiments on pools, grouping and ARM64 frames. A search of the main compiler sources, the local work register and the personal repository's pull requests found no pass that forwards a store across the loop back edge. [RUN-724](https://linear.app/wasmer/issue/RUN-724/performance-regression-when-i32load-and-i32store-target-the-same) links to [wasmer-engine issue 192](https://github.com/wasmerio/wasmer-engine/issues/192), closed after inactivity. The later example uses an x86 memory increment. That instruction cannot address the ARM64 load dependency.

The first repaired build completed the unchanged Wasmer matrix workload in 14.44 ms versus 4.58 ms for optimized C with floating point contraction disabled. The M3 Max disassembly shows a store followed by a load of the identical address on every iteration. C keeps that value in a register. Both versions write the intermediate results. The guest already computes its target address outside the loop.

## Scope

Follow Cranelift 0.139.0-rc.1, src/alias_analysis.rs::compute_and_update_aliases, for replacement using SSA aliases. Follow its treatment of traps, unmodeled operations and back edges. The compiler's own translator already marks ordinary heap operations with an alias region. Only full-width loads on simple loops with a single, unshared, locally defined memory qualify. Require a prior store, identical fixed addressing and matching types at every entry. Keep all stores and original trap sites. Unsupported shapes must compile with the existing path.

First record machine code, identity and behavior on existing releases. Check early exit, differing addresses, aliasing, narrow loads, calls, a trapping path, metering, atomic operations and extra loop entries. Verify byte equality and randomized inputs in release builds. Compare the unchanged module and an independent native implementation. Reject an optimization that relies on a specific program, dimensions or compile-time input.
