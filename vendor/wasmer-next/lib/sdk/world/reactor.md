# A shared guest with private sessions

`Reactor::compile(wasm, limits)` compiles and boots a bounded, import-free module once. A checkout borrows the current worker thread. Keep calling it on that thread. The first call restores a clean image. The next call in the same session uses the mounted state. Switching sessions saves the outgoing state once if its owner is still alive. Switching programs also saves the outgoing state. Dropping a session releases saved state and makes its active state disposable. A different checkout must mount a clean or private image before use.

## Guest interface

Provide a private, bounded exported memory, up to one exported fixed table of at most 8,192 function references, no passive segments, no reference globals and no automatic start. The module limit is 8 MiB. Export `_initialize() -> ()`, `boot() -> i32` returning one and three i32 getters named `text_ptr`, `output_ptr` and `value_ptr`. These point to disjoint 64 KiB buffers that remain valid after boot. Initialization, boot and the getters share fuel and a three second deadline. Compilation is a separate setup cost.

The caller provides a byte slice, a split offset within it and an absolute deadline. `run(length: i32, split: i32) -> i64` can read the bytes at the input pointer. Return the output length in the upper 32 bits and the result length in the lower 32 bits. The caller copies both channels before reuse. Buffer tails beyond the declared lengths are unspecified. A deadline already elapsed or an invalid request fails before dispatch. A guest trap, interruption or invalid response closes this checkout. Never retry that operation automatically.

## Measurement

Run `python3 benchmarks/wlk/reactor_sessions.py` from the repository root in the benchmark environment. Four release processes per version ran 513 independent ten-turn sessions each. All 41,040 partial sums agreed. Median warm time for a full ten-turn session fell from 59.792 to 4.833 µs. The 99th percentile fell from 78.292 to 10.458 µs. Final physical footprint was 3,998,152 and 4,022,728 bytes respectively.

The task is a small three-page Wasm counter. The first version saves every turn. The reactor copies messages and saves only live displaced sessions. Long, interleaved sessions still pay for private images. The test measures sequential reuse and cannot establish concurrent density or general interpreter performance. Existing worlds retain their original semantics.
