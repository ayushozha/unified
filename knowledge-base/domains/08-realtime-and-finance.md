# Domain 08 — Real-Time & Financial Simulation Infrastructure (`RT-01..15`, `FIN-01..15`)

## 1. Read First
- `SPECIFICATION.md` (Sections 8 & 9)
- `benchmarks/rl-bench/bench2_real_python_cliff.py` (`50.99 MiB`, `1.9M`-row financial trade ledger benchmark)

## 2. Core Invariants
- **Tail-Latency Discipline (`RT-02`, `RT-15`):** Real-time and backtesting benchmarks must track `p50`, `p95`, `p99`, `p99.9`, and `p99.99` latencies—preallocating memory (`RT-03`) and avoiding lock contention on the critical path.
- **Monetary Precision & Auditability (`FIN-08`, `FIN-09`, `FIN-14`):** Financial simulations and ledgers must enforce exact decimal/fixed-point or GAAP double-entry invariants (`SUM(debit) == SUM(credit)`) and deterministic event ordering across counterfactual market branches (`FIN-04`).
