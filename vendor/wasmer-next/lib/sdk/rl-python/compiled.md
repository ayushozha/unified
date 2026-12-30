# Run short integer feeds in WebAssembly

The opt-in `wasmer_rl.compiled.Monty` adapter accepts synchronous `feed_run` requests. Use the original `wasmer_rl.monty` API for the regular CPython sandbox.

```python
from wasmer_rl.compiled import Monty

with Monty() as pool, pool.checkout() as session:
    session.feed_run("balance = balance + 3", inputs={"balance": 2})
    assert session.feed_run("double(balance)", external_lookup={"double": lambda n: n * 2}) == 10
    assert session.backend == "wasm"
```

The adapter parses at most 2,048 UTF-8 bytes and 192 syntax nodes. Non-ASCII text is allowed only inside string literals. It accepts integer locals, assignments, arithmetic, bitwise operations, nonempty range loops and a terminal call to a currently authorized tool. It emits a checked, metered Wasm function. The host never executes Python source. A pool shares up to 64 immutable programs. Each feed supplies new input and permissions. A checkout owns the globals and a deadline. A numeric turn has an eight-million unit fuel limit. Timeout checks surround the bounded run.

The first unsupported feed, including wider arithmetic or a zero-trip `for` statement, starts the usual WASIX checkout and transfers the current JSON globals. Keep the pinned Python WebC package available through `WASMER_TEST_FILES` for this case. A feed can switch before its first effect. The adapter never retries a host call. It cannot transfer object identity through JSON. Tool values are snapshots. Use the original sandbox when code depends on object identity, tracebacks or dynamic name resolution. The closed session exposes the numeric transcript and optional WASIX tape as two separate entries. The numeric transcript has no binary replay contract.

## Temporary integer lists

`sum` and `len` accept an immediate list comprehension over one unfiltered `range`. Both support integers. For `len`, each item can also be a tuple of up to four integers, including the empty tuple. A reduction can be the final expression, the right side of an assignment or a side of a single integer comparison in an assertion without a message.

```python
with Monty() as pool, pool.checkout() as session:
    assert session.feed_run("sum([k*k for k in range(k)])", inputs={"k": 5}) == 30
    session.feed_run("assert len([(k, -k) for k in range(k)]) == 5")
    assert session.feed_run("k") == 5
```

The range sees the enclosing variables. Its iteration variable stays private, even when the range is empty. The guest writes every row to a private 2 MiB buffer. The length counts completed rows. Integer sums read the rows in order after the list is complete. The same fuel budget covers both passes. A shadowed builtin, host call, failed assertion, trap or exhausted buffer sends the original feed to WASIX before any speculative assignments are published.

## Count keys in a temporary integer dictionary

One unfiltered dictionary comprehension over `range` can be passed directly to `len`. Its key and value must both be supported integer expressions. The iteration variable is private.

```python
with Monty() as pool, pool.checkout() as session:
    code = "groups = len({row % buckets: row * row for row in range(row)})\ngroups"
    assert session.feed_run(code, inputs={"row": 19, "buckets": 5}) == 5
    assert session.feed_run("row") == 19
    assert session.backend == "wasm"
```

The guest evaluates every key and value, replacing the value when a key repeats. The private 2 MiB budget fits 65,536 slots holding a presence flag, key and value. On a collision the guest checks the full key and probes the next slot. A full cycle without a match, exhausted fuel or a failed integer operation sends the original feed to WASIX. The table is temporary. Saving it to a variable, using multiple comprehensions with the dictionary in one feed, using a surrounding loop or relying on callbacks also requires WASIX.

## Keep a small integer list between feeds

The optional compiler can also work with one named list per feed. Create it from a literal of signed integer expressions, append values and use `len` or `sum` in an arithmetic expression. A final reference to a list created or updated in that feed returns a copy.

```python
with Monty() as pool, pool.checkout() as session:
    session.feed_run("changes = [opening, -3]", inputs={"opening": 14})
    value = session.feed_run("changes.append(-5)\nsum(changes) * len(changes)")
    assert value == 18
    assert session.backend == "wasm"
```

Each feed restores the complete list into a fresh private Wasm page. A sum reads every live row in order. An append updates the rows and length inside the same metered call. The checkout receives the new values after the call succeeds. A cached program holds no checkout state.

The existing 64-parameter budget reserves 32 slots for scalar inputs and one for the count, leaving 31 list entries. The adapter checks that the updated globals still fit in a WASIX request. A larger list, aliases, a list passed directly as an input, a bare list read in a separate feed, mixed host calls, loops over the list or assigning the result of `append` switch the session to WASIX. If a later expression fails, Python runs the original feed against the earlier state so its partial changes remain visible.

## Read characters from a literal or repeated string

One feed can define a string from a literal, optionally repeat it by an integer expression and use its length and indexed Unicode code points. Negative indexes count from the end. A direct final index returns one character.

```python
with Monty() as pool, pool.checkout() as session:
    code = """
message = 'A猫🚲' * n
total = 0
for position in range(0, len(message), 3):
    total += ord(message[position])
total
"""
    assert session.feed_run(code, inputs={"n": 4}) == 260
    assert session.feed_run("position") == 9
    assert session.backend == "wasm"
    assert session.feed_run("message[-1]") == "🚲"
    assert session.backend == "wasix"
```

The guest stores one four-byte value per Unicode code point. Combining marks count separately. A 64 KiB page holds at most 16,384 code points. Repetition, index checks, character loads and the enclosing arithmetic share the normal fuel limit. The checkout retains the completed string and final integer globals. Reading a previous feed's string without redefining it, taking a slice or invoking a tool after saving text uses WASIX. A shadowed builtin, invalid index, failed assertion, unpaired surrogate or oversized result also delegates to the interpreter.

The SDK checks the projected globals, current inputs, bindings and code against the 65,536-byte request limit. This includes later scalar updates while text remains in scope. JSON escaping can use several bytes per character. A future request can be larger than the one that created the string. If combining it with the saved state exceeds the limit during transfer, the SDK raises `MessageLimitError` before execution. Earlier values remain available to a smaller request.

## Build a string conditionally

The same feed can append a literal or an indexed character from the current string. A single integer comparison can select an `if`, `elif` or `else` branch. Each branch can update names already assigned by that feed.

```python
with Monty() as pool, pool.checkout() as session:
    code = """
marks = '•'
for step in range(1, end):
    if step % every == 0:
        marks += '✓'
    else:
        marks = marks + marks[0]
marks
"""
    assert session.feed_run(code, inputs={"end": 6, "every": 2}) == "••✓•✓•"
    assert session.feed_run("step") == 5
    assert session.backend == "wasm"
```

Only the chosen branch runs. Each append writes the actual code points within the same 64 KiB page, using the old length for any index. The compiler limits the number of individual character stores in the generated module to 192. Repeated execution of those stores still consumes fuel and checks capacity. Aliases, a variable first assigned in a conditional branch, or text from a previous feed use WASIX. An error in the executed branch also uses WASIX so Python can report the exception and keep earlier assignments.

## Reproduce the measurements

Install the local release wheel and Pydantic Monty 1.7.0. Put the Monty worker on PATH. Run `python3 benchmarks/wlk/compiled_sessions.py` from the repository root. Read [the report](../../../../../records/INT-02a/02-experiment-and-benchmark.json) for first-use costs, throughput, the host process footprint and the result digest. The four warm medians improved on this Mac. First use was slower than Monty for three of the four cases. The separate upstream interpreter and pool suites need independent results.
