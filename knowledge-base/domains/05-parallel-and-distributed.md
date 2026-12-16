# Domain 05 — Parallel & Distributed Execution (`PAR-01..15`)

## 1. Read First
- `benchmarks/forge-1m/src_shared/forge_runner.rs` (1,000,000-sandbox parallel execution pool)
- `benchmarks/omniworld/engine/src/main.rs` (16-core `ThreadWorldPool` multiplexing `32,768` live Python+SQLite worlds)

## 2. Core Invariants
- Never share a non-shared `wasmer::Store` concurrently across OS threads without synchronization; prefer **one `Store` + warm executor pool per pinned worker thread** with work-stealing across thread queues (`PAR-06`) and zero-copy shared-memory `Arrow`/ring buffers (`PAR-05`, `ENG-19`) across the host boundary.
- Enforce backpressure (`PAR-09`) and memory watermarks before admitting new branch expansions so tree search cannot push host RSS into swap.
