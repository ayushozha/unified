# INT-02m · Temporary lists in the optional integer compiler

`len([f(i) for i in range(n)])` can raise while evaluating an item. A shortcut based on the bounds would lose that behavior. The new path accepts pure integer expressions and short tuples. Guest memory holds a length and packed rows. Empty tuples share one zero-arity value. A second pass reads scalar rows for `sum`. Calls in the element expression still go through WASIX.

The iterator is private even when it has the same name as a bound. Empty comprehensions are safe because they do not bind an outer name. Empty `for` statements retain their existing fallback. Both the 2 MiB memory bound and the existing eight-million fuel budget apply. All 600 checks across 12 independent program families matched the reference values and retained the enclosing binding. The fixture tests also read back the guest rows and check failed assertions, overflow and effects.

[First use, repeat checkouts and memory](../../records/INT-02m/03-blast-radius.md) show why scope matters. Both original tuple programs won on first use. Across the six independent controls, warm checkouts won against both versions of Monty, while four first-use samples per case were inconclusive.
