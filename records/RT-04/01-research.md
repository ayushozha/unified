# RT-04 · Opt-in CPU placement on the native worker pool

## Baseline

Private main 81d8d91 does not yet contain the local World SDK. Within the working branch, `vendor/wasmer-next/lib/sdk/world/src/batch.rs::Pool::build` lines 32–65 starts a fixed Rayon pool after reserving lanes. `Pool::apply` lines 77–123 stages every lane on those workers. No processor policy is installed. `admission.rs` lines 50–76 already releases construction reservations on errors. The WLK kernel's `sys_sched_setaffinity` in `wlk/crates/kernel/src/sched.rs` lines 986 onward configures a guest mask, not these host threads. No open private PRs. Related merged private PRs 6 and 8 do not configure the native pool. The Linear CPU isolation search identified a separate Edge cgroup ticket.

## Design

Use [Rayon's broadcast](https://docs.rs/rayon/latest/rayon/struct.ThreadPool.html#method.broadcast) to configure each newly created worker once and collect its result before handing out any pool or fork. Keep the existing constructors unchanged. Linux [sched_setaffinity](https://man7.org/linux/man-pages/man2/sched_setaffinity.2.html) with thread ID zero targets just the calling worker. Restrict requests to distinct logical processors inside each worker's inherited mask. Read the mask back. CPU affinity does not exclude unrelated processes from that CPU. The current mask and available parallelism may reflect different limits inside a container. Respect both.

On macOS use [Apple thread quality of service](https://developer.apple.com/library/archive/documentation/Performance/Conceptual/EnergyGuide-iOS/PrioritizeWorkWithQoS.html) through the locked libc bindings. Check the requested class and relative priority via pthread_get_qos_class_np. This is a scheduling priority, not exact core assignment. Reject unsupported requests and avoid changing the host thread. Avoid a custom thread creation handler, global pool changes and per-call setup.

## Checks

Verify caller and worker placement before and after real Wasm batches, uneven lane counts, unsupported or disallowed choices, duplicate processors, partially failed initialization, reservation release, shared budget limits, trap rollback, and the unchanged default path. Compare complete warmed batch latency and throughput with the same actions and worker count. Capture all tail percentiles and memory. Exercise Linux pinning in a local guest separately from macOS priority. No exclusivity or speed guarantee.
