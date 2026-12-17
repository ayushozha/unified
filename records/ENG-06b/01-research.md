# ENG-06b · Preserve compile groups while reducing repeated scans

## Baseline

Personal main at 81d8d915 has no production branch. In vendor/wasmer-engine/lib/compiler/src/compiler.rs, build_function_buckets first sorts functions by decreasing byte length with decreasing local index as the tie break. The loop scans the entire remaining list and builds a new tail for every output group. In the worst case each remaining function starts a separate bucket. The current code rescans n(n−1)/2 rejected entries and allocates an oversized tail each time. Cranelift, LLVM and source-map planning all use the grouping. Empty modules, very large functions and equal sizes must stay deterministic.

The private PR history, current records, gap audit, crate sources and Linear matches for build_function_buckets show compiler defaults, metering work and ARM64 frame changes. I found no change to this algorithm. Use the standard library [ordered map](https://doc.rust-lang.org/std/collections/struct.BTreeMap.html) to select the largest function that fits, keeping the existing local-index tie break. This differs from worker reuse in ENG-06a. Keep the two patches independent.

## Scope and risks

No public API changes or alterations to Wasm bytes, validation, source ranges or generated code are intended. Preserve exact function order within and between buckets. Include oversized bodies, zero lengths, a zero budget, fitting exactly, mixed sizes and tied sizes. Require an independent differential oracle, randomized inputs and a direct check on work growth rather than a flaky wall-clock assertion. Keep tiny, one-bucket modules cheap. Verify grouping under the compiler and source-map test suites and collect timing and memory for small and large cases using identical inputs. An optimization in this phase alone cannot be claimed as an end-to-end compiler win.
