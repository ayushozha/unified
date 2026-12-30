# ENG-06e · Size the private Cranelift pool by emitted code objects

## Baseline

Private main and origin/main are both `2cff8de2`. The repository has no separate production branch. [PR 4](https://github.com/ayushozha/unified/pull/4) changed compiler selection and [PR 6](https://github.com/ayushozha/unified/pull/6) added fuel metering. Neither changes pool width. [RUN-649](https://linear.app/wasmer/issue/RUN-649) and [EDGE-1267](https://linear.app/wasmer/issue/EDGE-1267) describe the existing thread setting as a limit. I checked their comments, the personal repository PRs and branch history, the core-engine knowledge base and previous experiments.

The first paired pass measured six small Cranelift compile cases. Their mean point estimate was 894 µs on main, 906 µs on Wasmer Engine 8 alpha 5 (`073cda17`) and 392 µs on 7.6 (`5684dea9`). These are baseline observations only. The six labels cover five distinct Wasm files because counter and primes have identical bytes. The driver times Store and Module creation and destruction with an existing Engine. It does not measure Python startup.

## Source and alternatives

Paths are relative to `vendor/wasmer-engine`.

- `lib/compiler-cranelift/src/compiler.rs` in `CraneliftCompiler::compile_module_internal` creates a fresh Rayon pool with the configured width for every module. The default in `src/config.rs` is available CPU parallelism. Alpha 5 and 7.6 also start a pool per compilation. The new link stage is a separate contributor to investigate.
- `lib/compiler/src/source_map.rs` limits map workers to useful buckets. In `lib/compiler/src/compiler.rs`, `translate_function_buckets` starts one task per worker even for a single bucket. The body splitter uses the existing 100,000-byte threshold divided by three. Trampoline generation uses separate parallel iterators outside the private pool.
- `lib/types/src/module.rs` counts both local and imported functions in `ModuleInfo::functions`. Each local produces a body object, each import a dynamic trampoline, and each signature a call trampoline. In `lib/compiler/src/compiler.rs`, `emit_metadata_and_link` runs Wild in the installed pool. The pinned libwild 0.11.0 `src/lib.rs` documents that `Linker::run` uses this pool and ignores the thread flag. Linker work includes metadata and can split within objects. Object count is a sizing heuristic.
- ENG-06a (`3d6bfa02`) shares worker pools. ENG-06b (`2c6d7aef`) changes function packing. This trial keeps per-compilation ownership and existing bucket order. A cap based only on bucket count could starve the linker on modules with many imports or many small functions.

## Trial and checks

Keep the configured limit, cap the private pool by function count plus signature count and keep at least one worker for empty modules. Use a saturating sum. A zero-width Rayon setting would select its default thread count. Do not change validation, debug levels, compiler features, trampoline scheduling, progress callbacks, trap generation, link flags or artifact identity.

Check empty, import-only, mixed and larger modules, explicit small thread limits, source maps, progress completion, abort and retry, validation errors, runtime traps and recovery. Compare against the same frozen parent. Separate the stock driver from a thread-count sweep and verify that larger modules retain their worker budget. Fewer workers might slow one very large function, extensive debug metadata or a linker with internal parallelism. Linux and unrelated compiler tiers need separate evidence.
