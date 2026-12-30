# ENG-06f · Keep compiler trampolines in the private pool

## Starting point

Private main and origin/main both point to `2cff8de2`. There is no separate production branch. I checked the 15 personal PRs, including [compiler selection](https://github.com/ayushozha/unified/pull/4) and [metering](https://github.com/ayushozha/unified/pull/6), local branches, the engine knowledge base, [RUN-649](https://linear.app/wasmer/issue/RUN-649) and [EDGE-1267](https://linear.app/wasmer/issue/EDGE-1267). The existing thread setting limits compiler parallelism. ENG-06a reuses workers, ENG-06b changes body grouping and ENG-06e caps worker count. This experiment is independent of those three changes.

## Code and evidence

- In `vendor/wasmer-engine/lib/compiler-cranelift/src/compiler.rs`, `compile_module_internal` builds a private Rayon pool for each compile. `translate_function_buckets` and `emit_metadata_and_link` in `lib/compiler/src/compiler.rs` use it. The two parallel iterators for call and import trampolines run outside it in main and alpha 5 (`073cda17`).
- The pinned Rayon 1.12 slice iterator uses `LengthSplitter::new` in `src/iter/plumbing/mod.rs`. It asks for the current thread count even for a single element. Rayon Core 1.13 `src/registry.rs` initializes the global registry for that query outside an installed pool. `current_thread_index` reads only thread-local state. `use_current_thread` would leak local registry state per Rayon Core `src/lib.rs`.
- In `vendor/wasmer-next/lib/sdk/world/src/lib.rs`, `Program::with_config` creates a metered Cranelift engine, compiles and instantiates a module and captures its starting state. Checked arithmetic in `_numeric.py` can emit multiple signatures, including one for overflow checks. Compiled plans already serve subsequent calls. The existing engine sweep uses a reused engine and discards warmups, so it cannot measure the first global registry startup.

## Trial

Follow the existing LLVM backend in `lib/compiler-llvm/src/compiler.rs`, which runs trampoline generation under the compiler pool. Install the two groups together and preserve their order. Keep the original path inside caller-owned Rayon pools and with progress or debug callbacks so that callback context, aborts and nested compilation remain unchanged. Retain the current worker limit, lifetime and source-map behavior. Do not change code generation, validation, interrupt checks, fuel, linking or public APIs.

Use an isolated native process to show a plain compilation leaves the global pool available for the embedder to configure. Check the caller's pool width and identity during progress, abort and re-enter compilation, then check metered execution, both call directions, invalid modules and traps. Compare first and subsequent constructions in fresh processes as well as steady-state compilation. Watch for the cost of an extra pool handoff and slower multi-signature modules. The hypothesis is unmeasured.
