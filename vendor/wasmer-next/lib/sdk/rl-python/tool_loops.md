# Independent callback loops

The opt-in compiled adapter handles an integer `range` loop that calls a single authorized function and ignores its return. Arguments may be positional, named or calculated from the iteration value and current integer locals. The range and all arithmetic execute in a metered Wasm world. It writes the arguments and index to a bounded private buffer. The adapter visits the resulting records in order on the checkout thread. The callback cannot see future records.

```python
from wasmer_rl.compiled import Monty

seen = []
with Monty(exchanges=1024) as pool, pool.checkout() as session:
    session.feed_run("for k in range(1000):\n    record(k)", external_lookup={"record": seen.append})
    assert session.feed_run("k") == 999
assert seen == list(range(1000))
```

The default is 63 exchanges. Both the feed and each tool call cost one. You can choose up to 4,096. The original WASIX path keeps its own smaller limit. The compiled transcript also has a four MiB payload limit. An exhausted exchange budget refuses the whole prepared stream before dispatch. A cancellation, deadline, too-large reply or callback failure can stop a stream partway through. The host is responsible for effects that already happened. They never run again automatically.

The [experiment](../../../../../records/INT-02b/02-experiment-and-benchmark.json) uses the actual [Monty pool workload](https://github.com/pydantic/monty/blob/46a2daa8a6273216bd3969d23576bfcfa998b460/crates/monty-bench/benches/pool.rs#L150). Set `MONTY_ROOT` to that release and run `python3 benchmarks/wlk/callback_streams.py` with both packages on CPython 3.14. Each process makes one initial checkout and 100 timed warm checkouts. Set `UNIFIED_RAW` to retain individual samples. This comparison uses Python on both sides. The upstream Rust driver times a different boundary.
