# SDK-02 · Native Rust API for independent WebAssembly worlds

Wasmer StoreBox stays on its thread. Keep an executor per worker and move only compiled code and immutable checkpoints between workers. Mount the committed image for each call, and discard the attempted update on a trap or exhausted fuel.

The [Rust guide](../../vendor/wasmer-next/lib/sdk/world/README.md) uses a bounded program with a private memory. A worker caches its most recent store. A program switch replaces that cache. The [measurement](../../records/SDK-02/02-experiment-and-benchmark.json) compares repeated compilation with one warm program.
