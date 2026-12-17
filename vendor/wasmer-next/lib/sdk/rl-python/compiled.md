# Run short integer feeds in WebAssembly

The opt-in `wasmer_rl.compiled.Monty` adapter accepts synchronous `feed_run` requests. Use the original `wasmer_rl.monty` API for the regular CPython sandbox.

```python
from wasmer_rl.compiled import Monty

with Monty() as pool, pool.checkout() as session:
    session.feed_run("balance = balance + 3", inputs={"balance": 2})
    assert session.feed_run("double(balance)", external_lookup={"double": lambda n: n * 2}) == 10
    assert session.backend == "wasm"
```

The adapter parses at most 2,048 ASCII characters and 192 syntax nodes. It accepts integer locals, assignments, arithmetic, bitwise operations, nonempty range loops and a terminal call to a currently authorized tool. It emits a checked, metered Wasm function. The host never executes Python source. A pool shares up to 64 immutable programs. Each feed supplies new input and permissions. A checkout owns the globals and a deadline. A numeric turn has an eight-million unit fuel limit. Timeout checks surround the bounded run.

The first unsupported feed, including wider arithmetic or zero iterations, starts the usual WASIX checkout and transfers the current JSON globals. Keep the pinned Python WebC package available through `WASMER_TEST_FILES` for this case. A feed can switch before its first effect. The adapter never retries a host call. It cannot transfer object identity through JSON. Tool values are snapshots. Use the original sandbox when code depends on object identity, tracebacks or dynamic name resolution. The closed session exposes the numeric transcript and optional WASIX tape as two separate entries. The numeric transcript has no binary replay contract.

## Reproduce the measurements

Install the local release wheel and Pydantic Monty 1.7.0. Put the Monty worker on PATH. Run `python3 benchmarks/wlk/compiled_sessions.py` from the repository root. Read [the report](../../../../../records/INT-02a/02-experiment-and-benchmark.json) for first-use costs, throughput, the host process footprint and the result digest. The four warm medians improved on this Mac. First use was slower than Monty for three of the four cases. The separate upstream interpreter and pool suites need independent results.
