# Reduce integer fields in the sandbox

The opt-in compiled adapter can fold integer fields from an ordered sequence of JSON tool results. Each batch crosses the existing JSON boundary. The compiler generates Wasm for the arguments and the reduction. The host still invokes the real function for each batch. It extracts only signed 64-bit integers for the Wasm kernel and retains the final JSON array and loop state.

```python
from wasmer_rl.compiled import Monty

def fetch(k):
    return [{"rate": k, "hours": 8}]

code = """cost = 0
for day in range(5):
    tasks = fetch(day)
    for task in tasks:
        cost += task['rate'] * task['hours']
cost"""
with Monty() as pool, pool.checkout() as s:
    assert s.feed_run(code, external_lookup={"fetch": fetch}) == 80
    assert s.feed_run("cost + day") == 84
```

The accepted form uses a literal integer seed, independent range calls, a single inner loop with an augmented assignment and a final read of the accumulator. It supports one through eight distinct literal keys and the arithmetic from the integer compiler. Other shapes use the previous path. A missing column, noninteger, invalid container or arithmetic trap **after a tool call** closes the session. No callback is repeated. Select the regular WASIX API for unrestricted Python and object identity.

[Results](../../../../../records/INT-02c/02-experiment-and-benchmark.json) use the exact [Monty record loop and data](https://github.com/pydantic/monty/blob/46a2daa8a6273216bd3969d23576bfcfa998b460/crates/monty-bench/benches/pool.rs#L172). Set `MONTY_ROOT` to v1.7.0, install both Python packages, and run `python3 benchmarks/wlk/record_folds.py`. The program checks the source digests, changes the run order and verifies every checkout. Both drivers pass all five fields to the worker. The first checkout includes the costs of starting the worker or compiling the guest functions.
