# PAR-09b · Native admission before batch staging

## Baseline and gap

`origin/main` is 81d8d91. The private repository has no production branch or upstream SDK batch implementation there. The current local `vendor/wasmer-next/lib/sdk/world/src/batch.rs::Pool::new` caps the size of an individual pool at 65,536 lanes. `Pool::apply` stages a fork for every input before publishing results. Different pools can submit independently. The limit on worker threads does not cap queued lanes or account for current memory use. The HTTP service change in PAR-09a does not govern these native callers.

I checked the parallel execution chapter, crate index, resource tests, PRs and Linear. `src/budget.rs::AgentBudget` counts actual guest calls and instructions. It must remain independent. The existing `lib/webgpu/src/native/mod.rs::GpuMemory::try_charge` provides a pattern for all-or-nothing checked atomic reservations. The macOS test in `tests/measure.rs::memory` reads both physical and resident bytes. Linux exposes current resident use in [proc status](https://man7.org/linux/man-pages/man5/proc_pid_status.5.html). Its number is approximate.

## Approach and blast radius

Use optional, cloneable admission shared by pools. Reserve the entire batch before it can queue or fork, with a bounded counter and automatic release on error or completion. Sample current memory once at admission. Use both resident and physical byte counts on Darwin because compression can shrink RSS. An invalid sample under an enabled limit must fail closed. Report saturation as a retryable I/O error without changing the existing error variants. Preserve existing constructors and the default fast path. A waiting queue inside Rayon would hold up urgent callers. Sampling once per lane would impose a system call in every step.

This is a preflight check, not an allocator cap. Tests must check a race for the last lanes, a refused pool, no credit loss on rejected resets and steps, release after traps, input order and reuse. Compare complete guarded and unguarded batches of active Wasm environments. Record raw admission overhead, throughput and both memory readings. No change to guest code, snapshot bytes, compiler, C ABI, or unguarded pool usage.
