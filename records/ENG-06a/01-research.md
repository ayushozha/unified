# ENG-06a · Bound worker creation on repeated compilation

## Baseline

The private main at 81d8d915 has no separate production branch. The vendored compiler-cranelift/src/compiler.rs CraneliftCompiler::compile_module_internal constructs a Rayon thread pool for each module. It uses the compiler's configured number of workers, normally the machine's available parallelism. The upstream alpha 4 code uses the same approach. build_function_buckets and the code generator may have only one body to process, but the pool still starts a full set of threads. Engine clones already share one compiler. A runtime with many clients should avoid holding one full pool per client.

Merged PR 4 covers compiler defaults, and PR 6 covers metering. The compiler-related matches in the private PR history, code, records and knowledge-base show no worker reuse change. The related Linear search returned ARM64 frame work (RUN-1190), a different optimization. No open review on the personal repository covers this change. The upstream [Rayon pool API](https://docs.rs/rayon/latest/rayon/struct.ThreadPool.html#method.install) supports repeated installs and nested work.

## Scope and risks

Keep all validation, feature settings, code generation, progress and callback paths. Do not cache a compiled answer. Reuse a pool for matching worker counts while a compiler owns it. A global index must not hold a strong owner. Create nothing on idle compiler construction. Recheck on a miss under a lock to avoid parallel build storms. Avoid executing user callbacks with the registry locked. Compiler failures must surface as errors without poisoning later compilations. Keep engines, signatures and module data private.

Test same-configuration sharing, different widths, simultaneous acquisition, nested compile activity and last-owner release. Verify real module compilation with an original driver, correct machine-code results and progress events. Measure the process after compiler drop as well as live. Workers may retain allocator pages while engines are alive. Isolate compilation changes from arithmetic and guest scripts.
