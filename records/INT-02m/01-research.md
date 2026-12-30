# INT-02m · Materialize bounded integer lists in Wasm

The private origin/main and this worktree start at 2cff8de2. The pinned wasmer-next c460f4a has the Program API. Unified added the optional compiled Monty adapter. I checked the SDK, the INT-02a through INT-02d records and memory cards, the INT-02f periodic loop branch, the active INT-02 branches, GitHub PRs across all states and Linear searches for Monty and compiled comprehensions. I found no list reduction in the adapter. The normal WASIX adapter remains the reference.

## Current behavior

Under vendor/wasmer-next/lib/sdk/rl-python/python/wasmer_rl, _numeric.py lines 77–117 check the plan, input types and guest traps. Lower.expr, for_range and emit at lines 152–301 support numeric locals, loops and external calls. They reject a list comprehension, so compiled.py lines 156–221 starts WASIX before any effect. _monty_guest.py lines 55–75 runs statements and returns the final expression separately. src/lib.rs lines 90–126 and 253–275 wrap Program and World. In lib/sdk/world/src/lib.rs lines 152–223, Program::with_config enables fuel and checks guest memory and imports.

CPython 3.13.0rc2 Python/compile.c lines 5342–5430 and 5650–5852 evaluate the outer iterable before rebinding the target, append each element, and restore scope. Python/bltinmodule.c builtin_len and builtin_sum_impl consume the resulting sequence. Use that order and the SDK's existing checked arithmetic. An inferred range length would skip element errors. A fused sum would discard the list and could encounter overflow before a later element error.

## Experiment and risks

Lower a single synchronous range generator per comprehension. Use a private induction local. Store every scalar or short fixed-width tuple in a bounded, private, typed buffer. Represent each empty tuple with a slot for the shared empty value. Measure length from successful appends and read the actual values in order for integer sum. Support direct results, numeric assignments and plain comparison assertions. Keep the existing eight-million fuel limit, syntax limits, checked overflow and per-feed fresh world. No host calls in the new plans. Unsupported syntax, shadowing, exhausted capacity, arithmetic traps and false assertions must route the original feed to WASIX before publishing any state.

Audit hidden target names, nested loops, negative and empty ranges, changed bounds, zero steps, callback count, false assertions and integer boundaries. Check stored bytes independently. The candidate can add up to 32 private pages per list program. Measure first use and warm checkouts separately, including physical footprint and RSS. Compare unchanged programs and returned values against the base and Monty. No ABI changes or compiler backend changes are planned.
