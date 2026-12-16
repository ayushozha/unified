# CHK-18 · A checkpoint barrier for cooperating environments

A consistent fleet image needs both guest state and the same instant of virtual traffic. Route every step through `Fleet::with` and finish external work before leaving it. `Busy` signals a step or a writer in progress. Retry at a safe point. A poisoned fleet must be discarded.

The embedder defines an independent, fallible fork of every mutable field. For Wasmer use `WorldSlot::fork_cow` and remount the slot on entry. A plain clone shares memory. Stage every fork before network validation and use only infallible swaps during commit. Never persist OS handles in an image.

The [group experiment](../../records/CHK-18/02-experiment-and-benchmark.json) restored eight memory buffers and a ring of 16 messages. A separate [compiled Wasm test](../../benchmarks/omniworld/engine/tests/fleet.rs) mounted four worlds across two independent checkpoints with UDP inputs.
