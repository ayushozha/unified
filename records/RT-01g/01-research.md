# RT-01g · Compare imported function signatures in place

## Baseline

Unified main at `2cff8de2` is the current head of the personal repository. There is no separate production branch. The resolver has been unchanged since the initial vendor commit `868fe732`. The RT-01d and RT-01f candidates separately speed up name lookup. Neither changes the compiler's type checks. The 15 existing Unified pull requests, the capability register and the Linear search for borrowed import signatures turned up no implementation here.

Paths below are relative to `vendor/wasmer-engine`.

* In `lib/compiler/src/engine/resolver.rs:21–68,297–337`, `resolve_import` constructs two owned `ExternType` values on every match. The expected and provided function signatures each own a parameter list and a result list. The same code is present in the [alpha 5 candidate](https://github.com/wasmerio/wasmer-engine/blob/073cda17/lib/compiler/src/engine/resolver.rs).
* In `lib/types/src/types.rs:247–275`, `ExternType::is_compatible_with` requires exact equality of both lists for functions. Tables and memories also require runtime size checks. The tag check in `lib/compiler/src/engine/resolver.rs:233–266` additionally compares full signatures.
* In `benches/import_functions.rs:7–53`, 1,000 functions have 995 non-empty parameter lists and 1,000 non-empty result lists. Copying both sides implies 3,990 non-empty slice copies in this resolver alone. This is a source count. Actual allocations and time savings remain to be measured.
* In `lib/engine/src/backend/sys/entities/module.rs:166–210`, the native engine checks that all imports belong to the store before linking. In `lib/compiler/src/engine/resolver.rs:79–208`, function trampolines are installed only after compatibility checks succeed.

## Choice and expected impact

Return the existing resolved import by reference. Compare the complete function signatures by reference and accept exact matches immediately. Retain the original typed path for other inputs and construct the same owned error details on failure. This avoids changing the public API, caching signatures, relying on hash equality or extending a borrow across trampoline installation. The engine's lookup by name and the compiler's compatibility check can be measured independently.

Check the compiler allocation count in isolation, then link and run real imports. Check the first bad argument, result, kind and missing import, including the reported module and field. The compiler resolver is shared by native backends. Cranelift, Singlepass and LLVM require separate verification. The JS and V8 host resolvers, ABI, start function execution, store ownership and serialized artifacts should be unaffected. Tests and timings have not run.
