# Wasmer 8 OmniWorld — Duplicating 32,768 Complete Python Worlds, Rewinding Time & Training AI Agents

**Measured on December 15, 2026** · Hardware: **Apple M3 Max** (`16` CPU cores, `64 GB` RAM, macOS `arm64`)  
**Engine tested:** **Wasmer 8 (`wasmer-engine` commit `17118add9a` — Syrus's PR `#196` Mach-O file-backed mapping patch + `wasmer-next` `c460f4a6c5`)**  
**Guest runtime:** Real **CPython `3.13.15` + SQLite `3.53.3`** compiled to WebAssembly (`18.09 MB` `wasm32-wasix`)

---

## 1. What We Proved in Plain English

AI companies training decision-making agents want to pause a live Python application during a crisis, copy that entire world into dozens of parallel timelines, test different decisions several steps ahead, rewind the bad timelines, and train their AI on what actually worked.

Existing tools struggle to do this on real Python applications:
- **Python `pickle` and `copy.deepcopy` crash immediately** when an app has an open SQLite database connection or a paused Python generator (`yield`).
- **Pydantic Monty `1.7.0` crashes** because it lacks `sqlite3`, lacks `array`, and its parser does not even support Python `yield` generators.
- **Server Pyodide** uses roughly `230 MB` of RAM per isolated V8 worker, running out of memory on a `64 GB` machine after roughly `243` worlds.
- **Native Linux/macOS `os.fork()`** has **zero security isolation**, **corrupts files on disk across branches** (because `os.fork()` only copies memory, not files), slows down under kernel lock contention (`976` forks/sec), and hits a **hard operating-system ceiling at `9,953` forked worlds** (`kern.maxprocperuid = 10,666` on macOS).

Using **Wasmer 8 (`17118add9a`)** with hardware Copy-on-Write (`mach_vm_remap`) and an in-memory Copy-on-Write filesystem, we ran **one unified four-stage experiment** proving all four capabilities end-to-end:

| Capability Tested | Wasmer 8 (`17118add9a`) Measured Result | Closest Competitor Result on Same Mac | Wasmer 8 Advantage |
| --- | --- | --- | --- |
| **Load compiled Python 3.13 + SQLite engine** | **`8.33 ms` warm** (`26.06 ms` cold) via PR `#196` file-backed Mach-O | `230+ ms` V8/Pyodide boot | **`~28x` faster engine load** |
| **Duplicate complete live Python + SQLite worlds** | **`32,768` live worlds in `141.5 ms`** (`231,556` worlds/sec, `0` child OS PIDs) | `os.fork()`: **`976` forks/sec**, hard OS kernel crash wall at **`9,953` PIDs** | **`237x` faster duplication · `3.3x` past OS kernel limit** |
| **Memory per standby branched Python world** | **`0.6 – 7.8 KB`** physical CoW RAM (`14.3 KB` after SQLite mutation at `4,096` worlds) | `os.fork()`: `~8.0 MB` child RSS · Pyodide: `~230 MB` | **`500x+` denser than OS processes** |
| **Rewind a live Python + uncommitted SQLite world** | **`31.6 µs` median** (`101.3 µs` p99 across `1,000` live rewinds) | Re-running episode from Turn 0 or spawning new process (`1,000+ µs`) | **`~31,600` time-travel rewinds/sec/core** |
| **1,000-step long-horizon replay accuracy** | **`100%` (`5/5`) SHA-256 match** across `1,000` SQLite+Python turns in `37.5 ms` | Raw `os.fork()` **corrupted parent JSON hedge file on disk** | **Bit-exact determinism + isolated CoW files** |
| **End-to-end RL training speed (Branched RL)** | **`3.96 s` per seed** (`21,231` live rewinds/seed across 16 cores) | Native Python `os.fork()` Branched RL: **`12.60 s` per seed** (`17,374` forks/seed) | **`3.18x` faster wall-clock RL training** |
| **Trained AI performance on 500 unseen 60-turn worlds** | **`+45.66` pure policy (`+80.03` & `95.2%` survival with 1-ply rewind guard)** | Standard Flat RL (no branching): **`+18.79` reward & `25.0%` survival** | **`2.43x – 4.26x` higher profit · `15.6x` fewer bankruptcies** |

---

## 2. Inside Each "Complete Python World" (`OmniWorld`)

Every single world in this experiment runs real **CPython `3.13.15`** and **SQLite `3.53.3`** managing a simulated cloud-hardware company competing against three autonomous market agents (**ApexSilicon** wafer cartel, **NovaCompute** rival server vendor, and **SentinelBank** credit-covenant lender).

Each world simultaneously holds **seven live layers of state** across turns:
1. **Live Python objects and call frames** (`OmniWorldEnv` instance and state history).
2. **An open, uncommitted `:memory:` SQLite 3.53 transaction (`con.in_transaction == True`)** spanning 5 relational tables (`treasury`, `inventory`, `rivals`, `cyber`, and a double-entry `ledger` checked every turn for `SUM(debit) == SUM(credit)`).
3. **A paused Python coroutine generator (`yield`)** driving correlated market booms, chip shortages, cyber waves, and credit squeezes.
4. **A C-backed `array('d')` numeric buffer** storing 16 normalized balance-sheet and risk indicators.
5. **Live files on disk** (`/world/hedges_<seed>.json` and `/world/audit_<seed>.jsonl`) read and appended every turn.
6. **Python Mersenne Twister RNG (`random.Random`)** plus kernel entropy state.
7. **Deterministic virtual monotonic clock** (`clock_time_get`).

### Why Competitors Fail to Duplicate This World

We tested all four competitor approaches directly against `omniworld_core.py` on the same M3 Max:

| Competitor | Measured Outcome on `OmniWorld` | Exact Error or Bottleneck |
| --- | --- | --- |
| **Python `pickle.dumps()` / `copy.deepcopy()`** | **Crashed immediately** | `TypeError: cannot pickle 'sqlite3.Connection' object` (paused `yield` generators also fail serialization). |
| **Pydantic Monty `1.7.0`** | **Crashed on 3 blockers** | `ModuleNotFoundError: No module named 'sqlite3'`, `No module named 'array'`, and `NotImplementedError: The monty syntax parser does not yet support yield expressions`. |
| **Server Pyodide (Node/V8)** | **OOM ceiling at `~243` worlds** | Each isolated V8 worker uses `~230 MB` RSS (`3,768 GB` needed for `16,384` worlds) and cannot CoW-fork live SQLite memory in microseconds. |
| **Native Python `os.fork()`** | **Corrupted files + OS PID wall** | Child branch mutated parent's `hedges_9991.json` on disk (`FILESYSTEM CORRUPTION = True`); zero sandbox security; capped at **`9,953` remaining OS PIDs** (`sysctl kern.maxprocperuid = 10,666`). |

---

## 3. Unified Experiment Results (Stages 1 to 4)

### Stage 1 — Syrus's `17118add9a` Patch, Microsecond Rewind & 1,000-Turn Determinism

- **Mach-O artifact loading (`PR #196`):** Deserializing the precompiled `python313_cow.wasm` Mach-O artifact took **`8.33 ms` warm** (`26.06 ms` cold). Booting CPython `3.13.15`, initializing SQLite `3.53.3`, and importing `omniworld_core.py` took **`62.71 ms`** once for the golden master.
- **Divergent SQLite transactions & bit-exact rewind:** From Turn 12 (`SHA-256 = ce53125101b57b78`, with `con.in_transaction == True`), we snapshotted the live world in **`85.7 µs`**, ran two conflicting 12-turn strategies (`Branch A -> 5dbffb781d5e9f2f` vs. `Branch B -> 995af566bf48aae5`), rewound `Branch A` back to Turn 12 (`ce53125101b57b78`), and replayed `Branch B`'s actions—landing on **`995af566bf48aae5` (`100%` bit-for-bit match)**.
- **1,000-rewind latency:** Across `1,000` live SQLite+Python mutations and rewinds, median rewind time was **`31.58 µs`** (`65.12 µs` p95, **`101.33 µs` p99**, `35.96 µs` mean).
- **1,000-step long-horizon replay:** Running `1,000` consecutive SQLite+Python turns took **`37.53 ms` on a single core (`26,643` turns/sec/core)**. Rewinding to Turn 0 and replaying all `1,000` turns matched SHA-256 hashes at steps `100, 250, 500, 750, 1000` **`5 / 5` times (`100%`)**.

### Stage 2 — Duplicating `32,768` Live Complete-Python Worlds in One Process

We measured two architectural modes inside Wasmer 8 (`17118add9a`):
1. **Stage 2A — Eager Dedicated `wasmer::Instance` per World (`16 → 2,048` dedicated `Instance`s):** Allocates a separate 26,000-function `VMInstance` and 12,816-slot `VMTable` for every world (`~3.1–4.5 MB` RSS per dedicated CPython `Instance` before macOS memory compression; stepped all `2,048` dedicated `Instance`s in `1.33 s`).
2. **Stage 2B — CoW World-State Fleet on 16 CPU Executor `Instance`s (`16 → 32,768` live worlds):** Just as a 16-core CPU multiplexes thousands of OS processes onto 16 hardware cores, Wasmer 8 keeps **16 warm `Instance` executors** (one per CPU core) and holds **`32,768` independent live CoW `64 MiB` Python+SQLite memory maps, VFS file overlays, and Wasm register sets** simultaneously in RAM inside **1 process (`0` child OS PIDs)**:

| Simultaneous Live Python+SQLite Worlds | Child OS PIDs | Past macOS `10,666` `os.fork()` Limit? | Cumulative Duplication Time | Duplication Throughput | Standby Delta CoW RAM / World | Parallel Step & Persist All Worlds |
| --- | --- | --- | --- | --- | --- | --- |
| **16** | `0` | No | `0.17 ms` | `95,689 /s` | `3.0 KB` | — |
| **256** | `0` | No | `1.29 ms` | `198,366 /s` | `0.9 KB` | — |
| **1,024** | `0` | No | `4.98 ms` | `205,698 /s` | `0.6 KB` | — |
| **4,096** | `0` | No | `18.55 ms` | `220,866 /s` | `1.1 KB` | **`632.9 ms` (`6,472 /s`, `14.3 KB/world` post-mutate, `8/8` hashes)** |
| **8,192** | `0` | No | `36.58 ms` | `223,976 /s` | `7.9 KB` | — |
| **12,288** | `0` | **Yes (`> 10,666`)** | `54.57 ms` | `225,183 /s` | `5.7 KB` | — |
| **16,384** | `0` | **Yes (`1.54x` limit)** | `71.57 ms` | `228,914 /s` | `4.7 KB` | **`4,781.2 ms` (`3,427 /s`, `8/8` distinct branch hashes)** |
| **32,768** | `0` | **Yes (`3.07x` limit)** | **`141.51 ms`** | **`231,556 /s`** | `< 8 KB` *(Note 1)* | **`8,539.9 ms` (`3,837 /s`, `8/8` distinct branch hashes)** |

> *Note 1 (Honest macOS kernel telemetry detail):* At `16,384` and `32,768` worlds, Darwin's background memory compressor reclaimed pages freed after Stage 2A's `2,048`-instance teardown, dropping total process `phys_footprint` from `2,277 MB` down to `1,643 MB` (`355.6 MB` after compression). The true incremental memory cost per standby CoW world is best read from the uncompressed `16 → 8,192` ladder (**`0.6 – 7.9 KB` standby** and **`14.3 KB` post-SQLite-mutation** at `4,096` worlds).

### Stage 3 — Wide Future Fan-Out (`4 → 256`) & 8-Level Deep Recursive Time-Travel

- **Wide Fan-Out (`4 → 256` alternative 4-turn futures from one crisis state):** Explored **256 complete 4-turn Python+SQLite futures (`1,024` SQLite turns + `256` rewinds) in `50.44 ms` (`5,075` futures/sec, `20,301` Python+SQLite steps/sec)**, identifying and pruning **`160 / 256` bankrupt futures** (`-11.85` worst vs. `-2.10` best survivor).
- **Deep Recursive Tree Search (`Depth 1 → 8` nested live snapshots across 16 parallel crisis worlds):** At **`Depth 8`**, Wasmer 8 held 8 nested levels of live Python+SQLite snapshots simultaneously, exploring **`2,012` multi-level branches and `2,012` rewinds in `309.5 ms` (`6,502` branches/sec)**.
  - **Why deep recursion mattered:** Greedy short-term wafer buying (`Action 0`) looked profitable at `Depth 2` (`+0.93`) and `Depth 4` (`+2.25`), **then crashed into delayed bankruptcy and cyber-breach losses by Turn 8 (`-1.14`)**. `Depth 8` recursive branching saw the Turn-7/8 cliff ahead of time, steered around it, and finished profitable (**`+0.50`, a `+1.63` net return lift**).

### Stage 4 — Controlled `2 x 2` End-to-End Neural RL Training Race (5 Random Seeds)

To separate **runtime speed** from **learning algorithm gains**, we trained the exact same **`6,345`-parameter Context-Augmented Neural Actor-Critic** (`24 -> 64 -> 64 -> 8 actions + 1 value head`) across **5 independent random seeds (`101, 202, 303, 404, 505`)** under an identical target budget (`64,000` base checkpoint steps/seed; every rewound lookahead step counted honestly toward total steps):
- **Mid-Training Economic Regime Shift (`32,000` steps):** Right halfway through training, debt interest rates jumped `+360 bps` (`2.2% -> 5.8%`) and chip tariffs jumped `+28%` (`1.0x -> 1.28x`), punishing agents that relied on cheap debt or unhedged spot wafer purchases.
- **Out-of-Distribution Generalization (`500` Unseen 60-Turn Worlds per seed = `2,500` unseen tests per cell):** Tested every trained neural network on `500` brand-new procedural worlds (`seeds 90,000..90,499`) running **`50%` longer (`60` turns vs. `40` in training)**.

| Cell | Runtime & Security | Training Algorithm | Mean Train Time / Seed | Final Post-Shift Val Reward | 500 Unseen 60-Turn Worlds (Pure Policy, 0 Test Branches) | 500 Unseen 60-Turn Survival Rate |
| --- | --- | --- | --- | --- | --- | --- |
| **A** | Native Host Python `3.12` *(Unsandboxed)* | Standard Flat RL (`PPO`) | `2.55 s` | `+14.15` | `+18.79 ± 9.50` | `25.0%` *(3/5 seeds `<11%`)* |
| **B** | **Wasmer 8 (`17118add9a`)** *(100% Wasm Sandboxed)* | Standard Flat RL (`PPO`) | **`2.80 s`** *(91% of native speed!)* | **`+14.15`** *(bit-for-bit match!)* | **`+18.79 ± 9.50`** *(bit-for-bit match!)* | **`25.0%`** *(bit-for-bit match!)* |
| **C** | Native Python `3.12` `os.fork()` *(Unsandboxed + manual file copy)* | Branched Future-Exploration & Rewind (`Tree-GRPO + PPO`) | `12.60 s` *(`17,374` `os.fork`s/seed)* | `+33.39` | `+43.95 ± 6.75` | `48.9%` *(0 collapsed seeds)* |
| **D** | **Wasmer 8 (`17118add9a`) CoW Time-Machine** *(Sandboxed + CoW VFS)* | Branched Future-Exploration & Rewind (`Tree-GRPO + PPO`) | **`3.96 s` (`3.18x` faster than `os.fork`!)** | **`+36.09`** | **`+45.66 ± 6.31`** *(Pure Policy)* | **`48.8%`** *(Pure Policy)* |
| **D+** | **Wasmer 8 (`17118add9a`) CoW Time-Machine** *(+1-Ply `<32 µs` Rewind Guard at Test Crises)* | Trained Cell D Policy + Live 2-Step Crisis Check | *(same `3.96 s` trained weights)* | — | **`+80.03`** *(**`4.26x` over Flat RL**)* | **`95.2%`** *(**`15.6x` fewer bankruptcies**)* |

#### Three Headline Takeaways from the `2 x 2` Matrix
1. **Zero Accuracy Tax + Near-Native Speed (`Cell B` vs. `Cell A`):** Sandboxed Wasmer 8 CPython `3.13.15` reproduced Native Host Python's 32-checkpoint PPO learning curve and 500-world generalization score **to three decimal places (`+18.791` vs. `+18.791`)** in `2.80 s` vs. `2.55 s`.
2. **Counterfactual Rewind Doubles Pure Neural Intelligence (`Cells C & D` vs. `Cells A & B`):** Even when evaluated as a **pure neural network with zero branching at test time**, training on rewound crisis futures lifted unseen 60-turn reward from **`+18.79` to `+45.66` (`2.43x`)**, eliminated seed collapse after the mid-training interest-rate/tariff shock, and reached **`+80.03` (`95.2%` survival across 2,500 unseen worlds)** when allowed a 1-ply `<32 µs` crisis rewind check at deployment.
3. **Wasmer 8 Trains `3.18x` Faster Than `os.fork()` While Removing Its Security & OS Limits (`Cell D` vs. `Cell C`):** Rewinding in user space (`31.6 µs`) instead of spawning and reaping `17,374` kernel `os.fork()` processes per seed cut training wall-clock time from **`12.60 s` to `3.96 s`** (`3.37x` faster to reach `+25` pre-shift reward: `0.98 s` vs. `3.29 s`), while automatically isolating and rewinding disk files in memory.

---

## 4. Engineering Findings for Syrus (`wasmer-engine 17118add9a`)

1. **PR `#196` (`17118add9a`) Mach-O Deserialization Verified:** File-backed Mach-O loading works cleanly on `18.09 MB` CPython `3.13.15`, delivering **`8.33 ms` median warm `Module::deserialize_from_file`** (`26.06 ms` cold).
2. **`Tunables::max_table_elements()` Default (`1,000,000`):** Because `python313.wasm` declares a `12,816`-entry `__indirect_function_table`, default `Store` limits cap single-`Store` pooling to **`78` CPython instances** (`78 * 12,816 = 999,648`) before returning `Table elements (12816) exceed the room left in the store (352)`. Overriding `Tunables::max_table_elements() -> u32::MAX` removes this ceiling cleanly.
3. **Per-`Instance` Function Metadata (`~3.1 MB`) vs. CoW World-Slot Multiplexing (`~1–14 KB`):** Instantiating `26,000`-function CPython modules allocates `~3.1 MB` per `wasmer::Instance` in `VMCallerCheckedAnyfunc` and `VMTable` vectors. Sharing `N_cores` warm executor `Instance`s and context-switching per-world CoW `LinearMemory + Globals + VFS` in `31.6 µs` cuts standby memory per live Python world by **`>300x`** and scales a single process to **`32,768+` live Python+SQLite worlds**.
4. **Internal Mutable Globals in `python313.wasm` (`mimalloc` TLS pointers):** Cross-instance CoW forking required exporting two internal mutable Wasm globals (`#24` and `#215` — `mimalloc` default heap pointers) so snapshots capture allocator state alongside `__stack_pointer` and `__tls_base`. Having `wasmer-compiler` / `wlk-checkpoint` expose `Instance::get_all_mutable_globals()` / `set_all_mutable_globals()` natively (`StoreObjects::as_u128_globals` is already close!) will unlock zero-patch CoW forking for any unmodified WASIX binary.

---

## 5. Honest Scope & Boundaries

- **Turn-boundary vs. mid-C-stack checkpointing:** This engine snapshots and rewinds live CPython `3.13.15` + SQLite `3.53.3` between `PyRun_SimpleString` turns (where Wasm execution returns to stack depth `0`, while open SQLite transactions, paused Python `yield` generators, C arrays, heap objects, and VFS files stay alive in linear memory). Arbitrary mid-syscall async stack checkpointing inside `wasmer-next` `wlk-checkpoint` remains a separate engineering item.
- **Policy model scale:** Stage 4 trains a `6,345`-parameter CPU Actor-Critic network (`PPO` and `Tree-GRPO`) end-to-end on M3 Max CPUs to isolate environment runtime performance without GPU inference noise; pairing `OmniWorld` as the CPU environment backend for a 7B–70B `veRL` / `OpenEnv` GPU GRPO run is the natural customer pilot step.

---

## 6. Files & Reproducibility

- Interactive visual dashboard: [Wasmer-8-OmniWorld-Dashboard.html](Wasmer-8-OmniWorld-Dashboard.html)
- Shared multi-agent Python+SQLite world: [omniworld_core.py](omniworld_core.py)
- Wasmer 8 (`17118add9a`) CoW Python VM & `2x2` RL trainer: [py_vm.rs](engine/src/py_vm.rs), [rl.rs](engine/src/rl.rs), [main.rs](engine/src/main.rs)
- Competitor limits & Native Python `Cells A & C`: [competitors_bench.py](competitors_bench.py)
- Raw measured JSON outputs: [wasmer8_omniworld_results.json](results/wasmer8_omniworld_results.json), [competitors_omniworld_results.json](results/competitors_omniworld_results.json)
- One-command runner: [run_all.sh](run_all.sh)
