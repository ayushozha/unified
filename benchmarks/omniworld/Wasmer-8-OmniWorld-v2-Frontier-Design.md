# Wasmer 8 OmniWorld v2 ("ChronoLab") — Complete Engineering & RL/LLM Post-Training Design

**Date:** December 15, 2026  
**Baseline:** Extends Phase 1 ([Wasmer-8-OmniWorld-Report.md](Wasmer-8-OmniWorld-Report.md)) into the complete, zero-shortcut benchmark Suite on **Apple M3 Max (`16` CPU cores, `64 GB` RAM)** and **Wasmer 8 (`wasmer-engine` + `wasmer-next` WLK)**.  
**Hard Rule:** Zero silent substitutions. Every mandatory capability—unmodified WASIX packages, full `NumPy` + `pandas` + fitted `scikit-learn` + open `SQLite` branching, 8+ level recursion, 5-seed `PPO`, real `Qwen2.5-0.5B` CPU LoRA `GRPO` post-training, competitor convergence comparisons, unseen generalization, physical RAM accounting, and sustained fault-injection reliability—is treated as a hard pass/fail gate. *(Only GPU utilization % benchmarking is excluded.)*

---

## 1. Closing the 4 Phase-1 Gaps at the Root (No Binary Hacks, No Shortcuts)

Before running a single new benchmark, we fix the four architectural shortcuts from Phase 1 inside Wasmer 8 itself so the benchmark tests **real, reusable Wasmer 8 product capabilities**.

| Phase 1 Shortcut | Root Cause We Found in Wasmer 8 Source Code | Exact Engineering Fix for Phase 2 |
| --- | --- | --- |
| **1. Patched `python313.wasm` to export 2 internal globals** | `python313.wasm` keeps `mimalloc` TLS heap pointers in internal non-exported mutable globals (`#24`, `#215`). Standard `Instance.exports` only sees exported globals. | **Use `StoreObjects` internal global table (`~45` lines in `wasmer-engine`):** `wasmer-vm/src/store.rs` (`as_u128_globals` / `set_global_unchecked`) already accesses internal globals. Add `Instance::snapshot_mutable_globals(&store)` and `Instance::restore_mutable_globals(&mut store, &saved)` so **any unmodified `.wasm` / `.webc` binary** snapshots cleanly without binary patching. |
| **2. No `NumPy`, `pandas`, or `scikit-learn` branching** | `sqlite3` is statically compiled into `python313.wasm`, whereas `numpy 2.5.1`, `scipy 1.18.0`, `scikit-learn 1.8.0`, and `pandas` load dynamically at runtime via WASIX `dl_open` (`lib/wasix/exec/src/dynamic.rs`), creating 20–40 child side-module `Instance`s sharing one linear memory and growing `__indirect_function_table`. | **Multi-Instance Dynamic Linker Group Checkpoint (`wlk-checkpoint`):** Snapshot (a) the shared `LinearMemory` via hardware CoW (`mach_vm_remap` on macOS / `Base` sealed `memfd` + `MAP_PRIVATE` on Linux), (b) mutable globals across the main `Instance` **plus all `dl_open`-loaded `.so` side-module `Instance`s**, (c) `__indirect_function_table` entries, and (d) `OverlayFs` + FDs + virtual sockets + clock. |
| **3. Small 6,345-weight network instead of real GRPO** | Phase 1 only trained a fast numeric MLP policy (`PPO` + counterfactual distillation), not a token-generating language model with group-relative sequence rewards. | **Keep 5-seed `PPO` AND add real `Qwen2.5-0.5B-Instruct` CPU LoRA `GRPO`:** Run true Group-Relative Policy Optimization (`G = 8` multi-turn code/SQL/tool rollouts per prompt, token-level clipped GRPO ratio + KL penalty against frozen base weights, LoRA `r = 8` on `q,k,v,o_proj`) in PyTorch on the 16-core M3 Max CPU. |
| **4. Custom runner instead of standard WASIX workflow** | Phase 1 drove `PyRun_SimpleString` directly over a custom mini-WASI shim. | **Standard Unmodified WASIX Guest Protocol inside `wasmer-next`:** Run unmodified WASIX `python` with standard WASIX `.webc` / wheel mounts reading newline-delimited JSON tool turns over a standard file descriptor / pipe, triggering clean host-side `wlk-checkpoint` snapshots at turn boundaries (plus `Store::interrupter()` timeout enforcement). |

---

## 2. The New Multi-System Environment: `ChronoLab` (OmniWorld v2)

To force **every** library (`Python`, `generators`, `NumPy`, `pandas`, `scikit-learn`, `SQLite`, and `filesystem/HTTP code`) to carry real weight—and to test both **neural PPO** and **LLM code/tool GRPO** on the exact same world—each `ChronoLab` sandbox runs a **live, stateful AI-operated FinTech & Cloud Operations platform** with four coupled layers:

```mermaid
flowchart LR
    Agent["AI Agent\n(PPO Policy OR Qwen2.5-0.5B LoRA LLM)"] -->|"SQL / Python / Code Patch"| TurnGate["Wasmer 8 Turn & CoW Time-Machine\n(Snapshot <90 µs · Rewind <40 µs · 8+ Depth)"]
    subgraph Sandbox["Unmodified WASIX Python 3.13 Sandbox (CoW Memory + OverlayFs)"]
        DB["1. Live SQLite 3.53 DB\n6 Tables · Triggers · Open SAVEPOINT / BEGIN Tx"]
        DS["2. Live NumPy + pandas + scikit-learn\n25k-row Rolling DataFrame + Fitted Online Fraud/Churn Models"]
        SVC["3. Live Multi-File Python Repo\n/app/checkout.py · /app/risk.py · /app/pricing.py + pytest"]
        GEN["4. Paused Coroutine Generators\nMarket Shocks · Rival Cartel · Adversarial Fraud Waves"]
        DB <--> DS
        DS <--> SVC
        GEN --> DB
        GEN --> DS
    end
    TurnGate --> Sandbox
    Sandbox -->|"Read-Only CoW Snapshot"| Vault["Isolated Verifier Sandbox\n(Private Rubric + Holdout Labels — Zero Reward Hacking)"]
```

### Why Every Library in `ChronoLab` Must Survive Branching Intact

1. **Open Uncommitted `SQLite 3.53` Transactions (`con.in_transaction == True`):**
   - Holds 6 relational tables (`accounts`, `orders`, `inventory_lots`, `ledger` with double-entry GAAP SQL triggers, `incidents`, `model_registry`).
   - Multi-step accounting and order-settlement batches stay inside open `BEGIN` / `SAVEPOINT` transactions across turns so partial migrations can be committed in Branch A and rolled back in Branch B.
2. **Live `pandas.DataFrame` (`25,000` rolling rows) + `NumPy` C Arrays (`np.random.Generator` PCG64):**
   - Holds live streaming telemetry (`order_amount`, `ip_asn_entropy`, `device_velocity`, `supplier_defect_ppm`, `api_latency_ms`) in memory—mutated in-place each turn via `df.loc[...]` and `df.groupby(...).transform(...)` without re-reading from disk.
3. **Live Fitted `scikit-learn` Models Mutated Mid-Episode (`partial_fit` / Cython C Structs):**
   - Each sandbox holds a live `StandardScaler` + `SGDClassifier(loss="log_loss")` (online fraud/default gate) and a `DecisionTreeRegressor` / `Ridge` demand forecaster **already fitted in C/Cython memory**.
   - Mid-episode, an adversarial fraud ring or supplier defect shift hits the stream.
     - **Branch A:** Agent filters poisoned rows in `pandas`, calls `scaler.partial_fit(X_clean)` and `fraud_clf.partial_fit(X_clean, y_clean)`, and blocks the attack.
     - **Branch B:** Agent fits directly on uncleaned poisoned rows (corrupting `fraud_clf.coef_` in C memory!) or leaves stale thresholds, causing catastrophic chargebacks 4 turns later.
   - **Verification gate:** After rewinding Branch B back to the pre-crisis snapshot, `fraud_clf.coef_`, `scaler.mean_`, `df.values` CRC32, `np.random.Generator.bit_generator.state`, paused generator frame, and SQLite uncommitted B-tree rows must match the original snapshot **100% bit-for-bit**.
4. **Live Multi-File Python Codebase (`/app/*.py`) Under Real Software Bugs:**
   - Half of the tasks inject a real software/data bug into `/app/checkout.py`, `/app/risk.py`, or `/app/pricing.py` (e.g., floating-point currency drift, division-by-zero on empty cohorts, leaky SQL query, or inverted threshold). The LLM agent must diagnose it using `run_sql` + `run_python`, patch the file in `OverlayFs`, verify with `run_pytest`, and keep operating the business over the remaining turns!

### Dual Action Modes on the Same World
- **Mode 1 — Fast Neural RL Mode (`PPO` / `Recurrent PPO` / `MCTS`):** Exposes a 32-float observation vector (SQLite KPIs + `pandas` rolling quantiles + `sklearn` drift scores) and 12 macro-actions (triggering parameterized SQL, `pandas` cleaning, `sklearn` retraining, hedging, and debt operations) so we can run **`1,000,000+` steps across 5 seeds** cleanly.
- **Mode 2 — Multi-Turn LLM Tool & Code Mode (`Qwen2.5-0.5B-Instruct` LoRA `GRPO`):** The LLM receives structured incident/telemetry prompts and emits executable tool calls (`<sql>...</sql>`, `<python>...</python>`, `<patch file="...">...</patch>`, `<submit/>`) over **4 to 8 interactive turns** per episode!

---

## 3. Two Complete Training Pipelines: 5-Seed `PPO` + Real CPU LoRA `GRPO`

We do **not** choose between statistical multi-seed RL rigor and real LLM post-training—we run **both** on the M3 Max.

### Pipeline A — 5-Seed Neural `PPO` & `Recurrent PPO` Convergence Race (`2 x 2` Grid)
- **Model:** `128K`-parameter Recurrent Actor-Critic (`GRU` + 2 hidden layers) trained with clipped `PPO` + `GAE(gamma=0.98, lambda=0.95)` across **5 independent seeds** on 100-turn `ChronoLab` episodes (with mid-training regime shift at 50% steps).
- **4 Controlled Cells:**
  1. `Native Python Pool + Standard Flat PPO`
  2. `Wasmer 8 (Unmodified WASIX) + Standard Flat PPO`
  3. `Native Python os.fork() + Branched PPO`
  4. `Wasmer 8 CoW Time-Machine + Branched PPO`

### Pipeline B — Real `Qwen2.5-0.5B-Instruct` CPU LoRA `GRPO` Post-Training (`Flat GRPO` vs. `Wasmer 8 Tree-GRPO`)

This directly demonstrates Wasmer 8 inside an actual **LLM post-training loop** on your 16-core M3 Max CPU (`PyTorch` CPU `bfloat16`/`float32` using Apple AMX/Accelerate—zero GPU utilization required!).

#### Exact Model & LoRA Configuration
- **Base LLM:** Pretrained `Qwen/Qwen2.5-0.5B-Instruct` (`494M` parameters, Apache-2.0, runs comfortably in `<4 GB` RAM on CPU alongside thousands of Wasmer sandboxes).
- **LoRA Adapter (`peft` / pure PyTorch LoRA):** Rank `r = 8`, `alpha = 16`, targets `q_proj, k_proj, v_proj, o_proj, gate_proj, up_proj` across all 24 transformer layers (`~2.16M` trainable parameters = `0.44%` of model weights; AdamW `lr = 5e-5`, cosine schedule).
- **Task Dataset (`ChronoLab-Bench`):**
  - **Train split:** `240` procedurally generated multi-turn incident scenarios across 4 difficulty tiers (SQL ledger reconciliation, `pandas` anomaly cleaning + `sklearn` online model repair, Python microservice bug patching, and compound 6-turn financial/cyber crises).
  - **Unseen OOD Test split:** `200` held-out scenarios from **unseen procedural templates & unseen database schemas** (never seen during training!).
- **Verifiable Composite Reward Function (`R ∈ [-1.0, +2.0]`, graded inside the Isolated Verifier Sandbox):**
  - `+0.30` valid tool/SQL/Python execution without unhandled syntax/runtime crashes,
  - `+0.50` passing all private `SQLite` GAAP double-entry & SLA assertions,
  - `+0.60` `scikit-learn` holdout ROC-AUC `>= 0.85` after `pandas` data cleaning & `partial_fit`,
  - `+0.60` passing private `pytest` regression suite on `/app/*.py` + positive net company equity at episode end.

#### The Algorithmic + Systems Breakthrough: **Standard `Flat GRPO` vs. Wasmer 8 `Tree-GRPO` (`Vine-GRPO`)**

```mermaid
flowchart TD
    subgraph Flat["Standard Flat GRPO (Docker / SandboxFusion / Subprocess)"]
        P0["Prompt s0"] --> R1["Rollout 1: Turn 1 -> 2 -> 3 -> 4 -> 5 (Score R1)"]
        P0 --> R2["Rollout 2: Turn 1 -> 2 -> 3 -> 4 -> 5 (Score R2)"]
        P0 --> R8["... Rollout 8: Turn 1 -> 2 -> 3 -> 4 -> 5 (Score R8)"]
        R1 & R2 & R8 --> Adv1["Blunt Episode Advantage: Every turn gets same A_i\n+ Must re-run pandas/sklearn Turn 1..3 eight separate times!"]
    end

    subgraph Tree["Wasmer 8 CoW Tree-GRPO (Live Mid-Episode Branching & <40 µs Rewind)"]
        T0["Prompt s0 -> Trunk Turn 1 (SQL) -> Turn 2 (pandas load & feature build)"] --> Snap["Wasmer 8 CoW Snapshot (<90 µs)\nPreserves 25k DataFrame + Open SQLite Tx + Fitted sklearn!"]
        Snap --> B1["Branch 1 (Turn 3..5) -> Rewind <40 µs"]
        Snap --> B2["Branch 2 (Turn 3..5) -> Rewind <40 µs"]
        Snap --> B8["... Branch 8 (Turn 3..5) -> Rewind <40 µs"]
        B1 & B2 & B8 --> Adv2["Sharp Step-Level GRPO Advantage at Exact Decision Point\n+ Zero redundant Turn 1..2 pandas/sklearn re-execution!"]
    end
```

We run **three controlled LLM GRPO configurations** (`120` GRPO optimizer updates = `960` multi-turn group rollouts each):
1. **`Config L1` — Docker / `SandboxFusion`-style Stateless Replay + Standard Flat GRPO:** Runs `G = 8` full episodes from Turn 0 per prompt.
2. **`Config L2` — Docker / Subprocess Replay + Mid-Episode Tree-GRPO:** Tries to do mid-episode branching without VM snapshots by **replaying Turns `1 .. t-1` (`pandas` load + `sklearn.fit` + SQL setup) from scratch `G = 8` times** (`O(T^2)` environment overhead!).
3. **`Config L3` — Wasmer 8 Unmodified WASIX Time-Machine + Mid-Episode Tree-GRPO:** Snapshots the live `pandas` + `scikit-learn` + `SQLite` state once at Turn `t` (`<90 µs`) and rewinds across all `G = 8` LLM continuations in `<40 µs` (`O(T)` execution, zero replay tax!) **plus Dead-Group Hindsight Rescue** (explained in Section 4 below).

**CPU Wall-Clock Feasibility Check on Your 16-Core M3 Max:**
- With KV-cached batched generation (`G = 8`, `max_new_tokens = 96` per turn, `4` turns avg) on 16-core M3 Max CPU (`Accelerate` / AMX `bfloat16`/`float32`), `120` GRPO LoRA steps takes **`~30–40 minutes` on pure CPU**—fast enough to run reproducibly on one machine while producing real before-vs-after LLM weights, exact loss/reward curves, and held-out unseen accuracy gains!

---

## 4. "Anything Else Other Than That" — 5 Frontier Capabilities Competitors Cannot Match

To go **beyond** the review's 10-item checklist and establish a genuine technical landmark for RL infrastructure buyers, we add five advanced experiments that highlight capabilities impossible or prohibitively expensive in Docker, Monty, Pyodide, or `SandboxFusion`:

### Bonus 1 — The `O(T^2)` Replay Cliff vs. `O(1)` Wasmer Branching Benchmark
- **The real industry bottleneck:** Today's RLVR sandboxes (`SandboxFusion`, `Docker`, `Modal`, `E2B` stateless code runners) cannot fork a live Python + fitted `scikit-learn` + uncommitted `SQLite` session in `<100 µs`. When an RL algorithm (`Tree-GRPO`, `VinePPO`, `MCTS`) branches `G = 16` ways at Turn 15 after loading a 25 MB dataset and fitting `scikit-learn` models in Turns 1–14, **replay-based runners must re-execute Turns 1–14 sixteen times**!
- **What we measure:** Sweep episode depth `T ∈ {4, 8, 16, 32, 64}` with heavy `pandas` + `scikit-learn` setup in early turns. Show replay-based sandboxes scaling quadratically (`O(T^2)`, tens of seconds per node) while Wasmer 8 CoW branching stays **flat (`<100 µs` snapshot / `<50 µs` rewind at Turn 64 just like Turn 4)**.

### Bonus 2 — "Dead-Group" Hindsight Rescue in LLM GRPO
- **The LLM RL pain point:** In `DeepSeek-R1` / `veRL` GRPO training, whenever a hard prompt causes all `G = 8` rollouts to fail (`R = [0, 0, ..., 0]`), `std(R) == 0`, producing **zero gradient**—wasting 100% of those LLM tokens!
- **How Wasmer 8 fixes it:** Because keeping a rolling ring buffer of per-turn CoW snapshots (`[snap_1, snap_2, ..., snap_T]`) costs only **`~15–80 KB` of delta dirty pages per turn**, whenever all `G = 8` rollouts fail at Turn `k` (e.g. unhandled exception or SQL constraint violation), Wasmer 8 **instantly rewinds `<40 µs` to the last healthy turn `snap_{k-1}`** and samples a localized recovery group—turning dead zero-gradient groups into active learning updates and measuring the exact % reduction in wasted GRPO steps!

### Bonus 3 — Split-Memory Verifier Vault (Zero-Trust Anti-Reward-Hacking Proof)
- **The LLM RL pain point:** Coding/SQL agents trained with RL rapidly learn to **reward-hack**—reading unit tests from disk, inspecting Python `globals()` / `sys._getframe()`, monkey-patching `sqlite3` cursors, or overwriting score files.
- **How Wasmer 8 fixes it:** The agent executes inside Sandbox A (`ChronoLab` guest). At episode end (or each turn), the host takes a **read-only CoW memory + `OverlayFs` snapshot** of Sandbox A and mounts only the target database/output state into **Sandbox B (Isolated Verifier Wasm Sandbox)**, which holds the private holdout `scikit-learn` labels and grading tests in separate linear memory unreachable by Sandbox A. Tested against a **40-attack LLM Reward-Hacking Red-Team Suite**!

### Bonus 4 — Deep Recursive `Depth 12` MCTS + Whole-Market Multi-Sandbox Branching (`wlk-vnet-switch`)
- Push recursive branching beyond the mandatory `8` levels to **`Depth 12` (`8 → 12 → 16` nested live `pandas + sklearn + SQLite` snapshots simultaneously on the stack)** with exact post-unwind state hash verification at every single level `12 → 11 → ... → 0`.
- Connect **4 interacting unmodified WASIX Python sandboxes** (Platform, Rival, Supplier, Bank) over Wasmer 8's in-memory virtual TCP switch (`wlk-vnet-switch`) and **snapshot/rewind all 4 networked Python processes simultaneously**!

### Bonus 5 — Multi-Hour Production Soak & Chaos Fault-Storm Harness
- Run **sustained multi-hour continuous branching, stepping, and rewinding (`500,000+` branches)** while injecting **20% hostile/faulty LLM code**:
  - `while True: pass` infinite loops → interrupted cleanly in `50 ms` via `wasmer-engine`'s `Store::interrupter()` without killing the worker thread,
  - `np.zeros((10**9,))` `MemoryError` bombs → capped cleanly at sandbox boundary (`DynamicCowTunables`),
  - Cython/ctypes pointer crashes / stack overflows → trapped with `0` neighbor sandbox corruption,
  - Checking **memory-leak slope (`MB / 10,000 branches ≈ 0.00`)**, **0 cross-branch state leaks**, and **100% SHA-256 deterministic replay**.

---

## 5. Complete 10-Gate Acceptance Matrix (Nothing Passes Until All 10 Are Green)

| # | Mandatory Requirement | Concrete Test & Pass/Fail Criterion in `ChronoLab` (OmniWorld v2) | Competitor Baselines Compared Fairly |
| --- | --- | --- | --- |
| **1** | **Full Python runtime branching** | Snapshot, branch, mutate divergently, and rewind a single live process holding: Python objects, paused `yield` generator, `25k`-row `pandas.DataFrame`, `NumPy` arrays + PCG64 RNG, **fitted `scikit-learn` `SGDClassifier` + `StandardScaler` mutated via `partial_fit`**, open uncommitted `:memory:` `SQLite` transaction, and `OverlayFs` files. **Pass = 100% bit-identical SHA-256 across all 7 objects after rewind.** | `pickle` / `deepcopy`, `Pydantic Monty`, `Server Pyodide`, `Native Python os.fork()`, `Docker commit/checkpoint` |
| **2** | **Unmodified WASIX branching** | Run stock, unmodified WASIX `python` + unmodified WASIX `.so` wheels (`numpy`, `pandas`, `scipy`, `scikit-learn`) via `Instance::snapshot_mutable_globals` + `dl_open` side-module checkpointing. **Pass = SHA-256 of `.wasm` & `.so` files matches upstream registry 100% (0 binary edits).** | Stock Docker Python container, stock host Python `3.12` |
| **3** | **Recursive branching (`8+` levels)** | Execute **8-, 12-, and 16-level deep** nested snapshot/branch/rewind trees where every level mutates `pandas`, calls `sklearn.partial_fit`, and updates `SQLite` `SAVEPOINT`/tables. **Pass = Every unwind from Level `D → 0` restores exact parent SHA-256 (`0` state drift).** | Native `os.fork()` recursive process tree, Replay-from-Turn-0 (`SandboxFusion` pattern) |
| **4** | **Actual PPO training** | Train `128K`-param Recurrent Actor-Critic with clipped `PPO + GAE` across **5 random seeds**, publishing both *Reward vs. Wall-Clock Time* and *Reward vs. Environment Steps* curves (incl. mid-training regime shift). **Pass = Statistically significant convergence across 5 seeds.** | Native Python Pool `PPO`, Native `os.fork()` Branched `PPO`, Docker Worker Pool `PPO` |
| **5** | **Actual GRPO training** | Train `Qwen2.5-0.5B-Instruct` on multi-turn `SQL + pandas + sklearn + Python patch` tasks using true Group-Relative Policy Optimization (`G = 8` rollouts/prompt, clipped ratio + KL penalty). **Pass = Published GRPO reward, loss, and pass-rate curves.** | `SandboxFusion`-style Replay `Flat GRPO` & Replay `Tree-GRPO`, Native `os.fork()` `GRPO` |
| **6** | **LLM post-training (CPU LoRA)** | Pure CPU LoRA post-training (`r = 8`, `~2.16M` trainable params on 16-core M3 Max CPU, zero GPU utilization metrics). **Pass = Measurable multi-turn task-completion jump (`pre-LoRA %` vs. `post-LoRA %`) on valid SQL/Python/sklearn repairs.** | Base `Qwen2.5-0.5B-Instruct` (untrained), `Flat GRPO` LoRA vs. `Wasmer 8 Tree-GRPO` LoRA |
| **7** | **Model convergence** | Compare time-to-target-accuracy, reward vs. steps, reward vs. wall-clock minutes, and wasted zero-gradient groups across backends. **Pass = Controlled apples-to-apples curves with identical seeds & hyperparameters.** | Native Python, `os.fork()`, Docker / stateless replay runner |
| **8** | **Generalization** | Evaluate trained `PPO` policies and post-trained `Qwen2.5-0.5B` LoRA adapters on **`200` unseen procedural `ChronoLab` scenarios** (new SQL schemas, unseen fraud/defect distributions, longer horizons). **Pass = Significant OOD solve-rate & profit lift over untrained & flat baselines.** | All trained models evaluated on identical held-out OOD suite |
| **9** | **Memory efficiency** | Measure Darwin kernel `ri_phys_footprint` and `RSS` (`MB` base + `KB/branch` standby CoW + `KB/branch` post-`pandas`/`sklearn`/`SQLite` mutation) with `numpy + pandas + sklearn` loaded! **Pass = Honest uncompressed delta physical memory table up to hardware saturation.** | Docker containers, Pyodide workers, Native `os.fork()` with `pandas + sklearn` loaded |
| **10** | **Production reliability** | Multi-hour sustained soak (`100,000+` branch/rewind cycles) + 20% injected faults (infinite loops via `Store::interrupter()`, OOM bombs, C-extension crashes, 40 reward-hacking attacks). **Pass = `0` host crashes, `0` cross-branch leaks, `<0.1%` RSS drift, `40/40` hacks blocked.** | Shared process pools, Docker, Monty, `os.fork()` (showing disk-file corruption) |

---

## 6. Clean 4-Stage Build & Execution Order

So we build this cleanly without cutting corners:

1. **Stage A — Wasmer 8 Runtime Upgrade (`wasmer-engine` + `wlk-checkpoint`):**
   - Implement `Instance::snapshot_mutable_globals` / `restore_mutable_globals` in `wasmer-engine` (removing all `.wasm` patching).
   - Add `dl_open` side-module instance-group + `__indirect_function_table` checkpointing so unmodified WASIX `python` + `numpy 2.5.1` + `pandas` + `scipy 1.18.0` + `scikit-learn 1.8.0` + `sqlite3 3.53.3` passes a **12-level recursive CoW branch & rewind torture test** with 100% SHA-256 parity.
   - Verify `pandas` WASIX wheel availability (and build/package `pandas` Cython `.so` via `wasix` / `Anybuild` if not already in the local wheel cache alongside `numpy 2.5.1`, `scipy 1.18.0`, and `scikit-learn 1.8.0`).
2. **Stage B — `ChronoLab` Multi-System Environment + Split-Memory Verifier Vault:**
   - Build the unified `SQLite + pandas + online scikit-learn + multi-file Python service` world (`240` train tasks + `200` unseen OOD tasks) + 40-exploit anti-reward-hacking & fault-storm suite.
3. **Stage C — Competitor & Memory/Reliability Suite + 5-Seed Recurrent `PPO` (`2 x 2`):**
   - Measure physical RAM scaling (`numpy + pandas + sklearn` loaded in memory!), `Depth 12` recursion, `O(T^2)` replay cliff vs. Docker/`SandboxFusion`, multi-hour chaos soak, and the 5-seed `2 x 2` Recurrent `PPO` convergence race.
4. **Stage D — Real `Qwen2.5-0.5B-Instruct` CPU LoRA Post-Training (`Flat GRPO` vs. Replay `Tree-GRPO` vs. Wasmer 8 `Tree-GRPO`):**
   - Install `torch`, `transformers`, `peft` in the local M3 Max benchmark `.venv`, download `Qwen/Qwen2.5-0.5B-Instruct`, execute the full CPU LoRA GRPO training runs across competing backends, evaluate on the `200` unseen `ChronoLab` tasks, and publish all raw checkpoints, curves, and plain-English reports.
