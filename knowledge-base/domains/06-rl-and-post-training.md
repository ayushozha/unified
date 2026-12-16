# Domain 06 — Reinforcement Learning & LLM Post-Training (`RL-01..28`)

## 1. Read First
- `benchmarks/omniworld/Wasmer-8-OmniWorld-Report.md` & `Wasmer-8-OmniWorld-v2-Frontier-Design.md`
- `benchmarks/omniworld/omniworld_core.py`, `engine/src/rl.rs`, `competitors_bench.py`
- `benchmarks/rl-bench/Wasmer-8-RL-Bench-Report.md`

## 2. Core Invariants
- **Separate Infrastructure Gains from Algorithmic Gains:** Always evaluate RL training in a controlled **`2 x 2` grid** (`Competing Runtime vs. Wasmer 8` × `Flat RL vs. Branched/Rewind RL`) across multiple random seeds (`>= 5` for `PPO`), publishing **both** *Reward vs. Wall-Clock Time* and *Reward vs. Total Environment Steps* (counting every rewound lookahead step honestly!).
- **Split-Memory Private Verifiers (`RL-07`, `RL-25`, `SEC-10`):** Never keep private grading scripts, holdout `scikit-learn` labels, or expected answers inside the agent's writable Wasm memory or VFS. Grade against a read-only CoW snapshot inside an isolated verifier sandbox.
- **Distinguish Infrastructure Faults from Bad Model Outputs (`RL-09`):** Timeouts, OOM traps, and sandbox panics must be tagged distinctly from valid `0.0` task scores.
