# Ordered parallel environment steps

The original benchmark in benchmarks/omniworld/engine/src/main.rs creates 16 persistent workers for a fixed experiment. There is no pool in either public host SDK. World::fork already makes cheap, independent branches and World::step validates the result. Use these two operations for each batch. Keep worker stores private to their threads.

Use [Rayon ThreadPool::install](https://docs.rs/rayon/latest/rayon/struct.ThreadPool.html#method.install) with the version already in Cargo.lock. An [indexed iterator](https://docs.rs/rayon/latest/rayon/iter/trait.IndexedParallelIterator.html) paired with exact-length inputs keeps output order stable. Bound workers by host parallelism and batch length. Follow [PyO3 parallelism](https://pyo3.rs/main/parallelism.html) by moving Python arguments into Rust values before detaching. Only convert outcomes back to Python after returning to the interpreter.

Validate all lengths before dispatch. Stage an entire batch so failure after a guest write in any lane preserves every prior image and episode counter. Report the first failed index in input order. Test failed reset, trap, invalid flags, pathological sizes, mixed stops, shared templates, concurrent Python execution and identical outputs across worker counts. Measure sequential and parallel batches against the same independent ordered digest.
