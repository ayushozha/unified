# INT-02b · Stream bounded calls from Wasm to the authorized host

## Existing behavior and measurement

The private GitHub main 81d8d91 has no Monty SDK. The local compiled-session prototype fd35fcd includes INT-02. No matching open PR or Linear item was found. In vendor/wasmer-next/lib/sdk/rl-python, python/wasmer_rl/compiled.py lines 110–167 and _numeric.py lines 77–104 and 158–239 validate a feed and allow a single terminal external call after executing a numeric prefix in Wasm. They delegate a loop calling a function to WASIX. src/commands/rpc.rs lines 15–23 bound the low-level channel to 64 exchanges including startup. This prevents the existing backend from completing the [official Monty thousand-call loop](https://github.com/pydantic/monty/blob/46a2daa8a6273216bd3969d23576bfcfa998b460/crates/monty-bench/benches/pool.rs#L145-L170). The pinned v1.7.0 Rust driver measured 10.86 ms. The Python SDK driver measured 14.44 ms for a fresh checkout with every index verified.

## Design and alternatives

Use the existing lowerer and an import-free numeric world to compute a bounded stream of independent, ordered callback arguments. In src/lib.rs the immutable Snapshot implements a read-only Python buffer. In tests/test_world.py lines 19–27 its contents survive later guest writes. Consume only complete fixed-width records and keep the snapshot alive. Reuse the current feed's grant on the checkout thread, and recheck deadlines, cancellation, count and byte limits around each effect. Preserve the 63-exchange default and allow a host to choose a higher bounded allowance for this tier. An ordinary Python session still has the original limit.

Each iteration may call a host function with integer arguments, without using its reply in a later argument. Do not infer purity of the host function. Invoke it exactly once, validate replies and preserve order and observable loop state. Refuse or fall back while no effect has run. Never fall back after sending a call. A full reply-dependent loop needs a separate execution design. Raising the channel cap globally would weaken existing bounds and would still serialize both directions per callback. Parallel dispatch would change ordering.

## Test and measurement plan

Compare the upstream program byte for byte. Verify each argument, the empty result and count, changed bindings, zero iterations, descending and dynamic ranges, rejected budgets, wrong shapes, oversize replies, cancellation and callback exceptions. Verify the first failing index and lack of duplication. Check fresh checkouts, p50, p95, p99, memory and result hashes on the same host. Keep CPU tests and timed runs separate. No changes to the guest ABI or compiler backends.
