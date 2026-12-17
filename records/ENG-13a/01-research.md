# ENG-13a · Link OmniWorld on Linux and report the right counters

## Starting point

Private main 81d8d91, `benchmarks/omniworld/engine/src/main.rs` lines 28–45, imports Darwin's `proc_pid_rusage` unconditionally. In this local branch the same code is at lines 55–71. `incident.rs::handle` lines 84–88 and the benchmark entry points consume a pair in bytes. Linking live Linux worker paths needs a different implementation. There is no index for the benchmark binary in the generated vendored crate index. Searches of local source, the private PRs including 7 and 8, and Linear found no conversion of the two counters. RUN-1071 concerns compiler artifacts and does not provide process counters. The memory tests use Linux smaps on a separate branch, not in the worker.

## Decision

Use the [Linux kernel's process accounting interface](https://docs.kernel.org/filesystems/proc.html) and the [smaps definition](https://man7.org/linux/man-pages/man5/proc_pid_smaps.5.html). Return the proportional set size (PSS), which apportions shared pages, and resident set size (RSS). On Linux read `/proc/self/smaps_rollup` and fall back to summing exact Pss and Rss keys across mappings. A high water mark would not show a drop after release. Validate units and arithmetic, reject incomplete data and preserve the existing unavailable sentinel. Label the platform and counter names for worker consumers. No direct conversion from PSS to Darwin footprint. Keep Darwin calls gated on macOS and preserve their output.

## Scope and verification

No guest ABI, memory layout, credentials, network or service change. Test mixed mapping headers, non-UTF-8 paths, similarly named keys, missing fields, out-of-range values and actual platform counters. Link a release binary for Linux and compare the two Linux collection methods using the same memory workload. Bound the test to private, offline guests. Record their host footprint and RSS separately. Linux Python execution, full reinforcement learning workloads and production timing remain separate requirements.
