# INT-02s · Conditional updates to bounded Unicode strings

This local experiment starts at INT-02p d97a240c. Local main and origin/main are 2cff8de2. I checked the SDK source and history, INT-02e through INT-02p branches, earlier local PR and Linear research, the SDK chapter and generated crate index, and EC-127 through EC-130, EC-149 and EC-151 through EC-152. Fresh remote checks are outside this offline experiment. The opt-in compiler handles literal repetition and integer indexing. A conditional append still moves the whole session to WASIX.

Pinned Monty source 46a2daa8 includes both conditional accumulation and indexed text reads. Current interpreter costs remain high even for a live checkout. The hypothesis is that checked Wasm branching and private writes can reduce warmed latency for loops that build text conditionally. Measure first-use compilation separately. No source matching, skipped iterations, precomputed lengths, replay of earlier feeds or altered assertions.

## Design and bounds

Under vendor/wasmer-next/lib/sdk/rl-python, python/wasmer_rl/_numeric.py lines 98–130 and 428–444 describe the UTF-32 layout. Lines 162–213, 287–362 and 570–617 cover private execution, arithmetic, range loops, scope and fixed memory. compiled.py checks the combined request before committing any updated text and transfers prior values to WASIX on refusal. CPython 3.13.0rc2 Objects/unicodeobject.c PyUnicode_Append lines 11133–11202 checks capacity and allows in-place extension only when the old value can be modified privately.

Keep the existing single unaliased string and one private page. Only allow appending a literal or one checked character from the same string. Bound all literal stores in the module by MAX_NODES. Integer comparisons use the existing operators. Conditional branches may update already assigned names and cannot introduce a potentially unbound name. All executed stores and tests consume guest fuel. Retain the existing source, syntax, scope, wire and memory budgets. Delegate to WASIX on unsupported syntax, ambiguous scope, shadowed builtins, failed guards, traps and effects.

Check output bytes, scalar state, Unicode and escaped literals, nested branches, negative steps, changing inputs, skipped errors, aliasing, builtin shadowing, page exhaustion, fuel, assertion failure, partial state and transfer after later feeds. Keep this candidate optional and local.
