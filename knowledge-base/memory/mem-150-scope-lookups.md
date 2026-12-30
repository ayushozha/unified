# INT-02n · Builtins and late external grants

In the offline interpreter, a missing global goes through the guest dictionary subclass before CPython checks builtins. Calling a Python method just to raise `KeyError` adds work on every lookup. Before any grant, the one-way experiment lets CPython handle the miss. An existing closure still sees the same globals and retains the builtins from when it was created.

Activate the original hook on the first feed with external bindings. Never overwrite an observed guest override or invoke its descriptor while checking for it. Revocation still uses the current bindings even if an earlier feed kept a callable. Activating once gives up the speedup on later empty feeds. Guest reflection can see that `__missing__` is absent before activation.

The reversible alternative at `c1d77817` reads a function's `__code__` before each removal. That emits a guest-visible audit event. The one-way source at `1acea0ea` avoids that read. With tests at `f82c45d1`, the combined build passed 52 checks, including all 10 lookup controls. Those 10 controls also passed on unmodified main.

The [mechanism controls](../../records/INT-02n/03-blast-radius.md) found four clear warm-feed gains in 2,048-item loops. The local alias, no-builtin, sort, unused grant and previous grant controls were inconclusive. Keep these separate from full-program comparison scores.

The combined candidate with this change improved 18 standalone programs against the same SDK baseline. Its eight wins in 51 matched cases against each Monty version were unchanged.
