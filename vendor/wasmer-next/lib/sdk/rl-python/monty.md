# Pydantic Monty lookups in offline Python

The synchronous adapter follows the [Monty 1.7 checkout and feed interface](https://pydantic.dev/docs/monty/api/python/). Use it for scripts with JSON inputs, results and named host calls. Each checkout runs one isolated WASIX CPython interpreter. No Monty worker is needed for this path.

Set `WASMER_TEST_FILES` to the pinned test archive directory or pass `package=` with the bytes of the WebC labeled `python@3.13.5`. The SDK checks the digest. The interpreter in that archive reports `3.13.0rc2`.

Keep one `with Monty() as pool` block open for repeated checkouts. The first checkout loads a private offline client that keeps compiled modules available to later checkouts. Each session still starts a new Python process with its own workspace and callbacks. Closing the pool prevents new checkouts. An admitted session keeps its original client until the session closes, even if the pool is opened again.

```python
from wasmer_rl.monty import Monty

calls = []

def add(x, *, offset):
    calls.append(x)
    return x + offset

with Monty(request_timeout=30) as pool:
    with pool.checkout() as session:
        first = session.feed_run(
            "total = add(n, offset=5)\ntotal",
            inputs={"n": 7},
            external_lookup={"add": add},
        )
        assert first == 12
        assert session.feed_run("total * 2") == 24
    assert calls == [7] and session.tape
```

The guest compiles statements and returns the last expression, or `None` when there is none. Inputs bind immediately. A missing name in `external_lookup` resolves on demand, with a cached value or a callable. Functions and previously bound values persist in a session. A callable must be granted again on each feed that invokes it, even when the guest kept an alias. Treat all supplied functions and values as available to that feed. Validate arguments inside each tool. Host exceptions become a generic error in the guest. Catch `MontySyntaxError` and `MontyRuntimeError` from this module.

The guest keeps the same globals dictionary throughout a checkout. An explicit global takes precedence over an external binding, which takes precedence over a builtin. Before the first external binding, CPython handles ordinary missing names without calling a Python method. For example, `len(items)` can use the builtin while `globals()["len"]` raises `KeyError`.

This affects guest code that inspects the implementation of the globals dictionary. Its class initially has no `__missing__` method. The adapter installs the method once on the first feed with external bindings unless it has seen a guest override at a feed boundary. Later feeds use the same method to check their own bindings.

Use `print_callback(stream, text)` for text output. The default forwards output to the matching host stream. Treat output as untrusted. Protect `session.tape` after checkout ends. It includes code, inputs and replies, even when a later feed fails. Never automatically retry a failed tool call.

## Limits and differences

- The session deadline covers guest startup, idle time and every feed. Set `request_timeout` in seconds between 0.001 and 3600. Host callbacks run on the caller's thread and must set their own timeouts. A busy session refuses concurrent and nested feeds.
- Each checkout permits 63 exchanges after startup. Each feed and each lookup uses one exchange. A message including fields and JSON escaping must fit in 65,536 bytes. Send finite JSON values with string keys. Object identity, arbitrary classes and native Monty snapshots are outside this adapter.
- CPython supports different imports and diagnostics. This adapter covers synchronous `checkout(script_name=...)` and `feed_run(code, inputs=..., external_lookup=..., print_callback=...)`. It does not provide Monty's worker pool settings, type checker, remote execution, filesystem mounts or its per-allocation resource controls.

For the comparison install `pydantic-monty==1.7.0` alongside the release SDK, put its worker on PATH and run `python -m pytest tests/test_monty.py`. On macOS run `python benchmarks/wlk/monty_sessions.py` in the repository root. The benchmark reports checkout and feed times separately.
