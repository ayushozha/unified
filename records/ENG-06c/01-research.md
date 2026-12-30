# ENG-06c · Frame setup on ARM64

## Source and measurements

Personal main 81d8d915 has no production or integration branch. Its vendor/wasmer-engine/lib/compiler-cranelift/src/config.rs::Cranelift::flags always enables preserve_frame_pointers. Every guest function, including a zero argument no-op, pays that cost. A local ARM64 release of the repaired runtime measured about 15.5 ns per typed add against the native Rust baseline of about 2.0 ns. Most of that difference can come from the runtime boundary itself. This experiment addresses only a possible component of that gap.

The personal PRs, records, scope audit and main code contain no alternative leaf target. [Wasmer PR 199](https://github.com/wasmerio/wasmer-engine/pull/199) by the repository owner at 5542f40bd and [RUN-1190](https://linear.app/wasmer/issue/RUN-1190/measure-and-reduce-arm64-cranelift-frame-overhead-for-leaf-functions) already cover frame removal. Adapt the narrow compiler-side change to this fork. The reviewer specifically raised stack probes, ARM64 bounds and upstream ownership. This work stays local. The pinned Cranelift 0.139.0-rc.1 src/isa/aarch64/abi.rs::compute_frame_layout retains a linkage record for stack arguments, clobbers, regular calls, fixed storage and outgoing arguments. The opcode metadata classifies indirect, tail and exception calls as calls.

## Approach and risks

Keep all stack probes. Check the translated IR after middleware, rejecting memory operations, stack inspection, calls and potentially trapping instructions. Retain normal trampoline targets, non-ARM targets, profiling, debugger and source information modes. Also keep metered and interruptible configurations on the original target. Select the same ISA for code emission and unwind records. The fork uses Compiler::deterministic_id in artifact_cache_and_dag.rs. Distinguish compilation policies in that ID without coupling it to the architecture of the host.

Require a smaller eligible function on ARM64, identical protected lengths, checked arithmetic, exceptions, tail calls, a real trap and recovery. Compare code and time on the same host, including independent native and upstream controls. No benchmark-specific rules or unchecked calls. Do not infer total runtime performance from the change in machine code size.
