# Wasmer 8 RL Bench — 5 Real-World Benchmarks (`v8.0.0-alpha.4`)

**Tested on:** December 15, 2026 · **Hardware:** Apple M3 Max (16 CPU cores, 64 GB RAM, macOS arm64)  
**Target Runtime:** **Wasmer 8 (`wasmer-engine v8.0.0-alpha.4`, commit `19af563a6` + `wasmer-next` WLK `0.0.2`)**  
**Competitors Tested Live on the Same Machine:** Pydantic Monty `1.7.0`, Server Pyodide `314.0.8` (Node.js), Linux/OS Process Pools (`SandboxFusion` / `dify-sandbox` style), Shared-Process Native C/C++ (`EnvPool` / `PufferLib` style), Docker, Firecracker check, and Unsandboxed Local Python `3.12`.

---

## Executive Summary (In Plain English)

When AI companies train or test models using reinforcement learning (RL), their GPUs generate thousands of actions or code answers at once and wait for CPU sandboxes to run and grade them.

Toy benchmarks only test how fast an empty sandbox prints `"hello"`. Real AI training breaks down in five specific places. We built **Wasmer 8 RL Bench** to test **Wasmer 8 (`8.0.0-alpha.4`)** across all five real-world bottlenecks on the exact same machine:

| # | Benchmark | Simple Question We Tested | Wasmer 8 (`8.0.0-alpha.4`) Result | How Competitors Did |
|---|---|---|---|---|
| **1** | **4,096 Tasks at Once (Waiting on the Slowest Task)** | When GPUs fire 4,096 grading tasks at once, how long until the **very last task** finishes? | **`305.2 ms`** total for all 4,096 fresh sandboxes (`0.12 ms` typical task, **`26.1 MB` RAM**) | **3.8× faster** than Monty (`1,155 ms`, `192 MB`), **16.4× faster** than Pyodide (`5,010 ms`, `1.84 GB`), **55× faster** than OS processes (`16,765 ms`) |
| **2** | **Real Python Libraries, 51 MB Data & Live Web App** | What happens when AI code uses `numpy`, `scikit-learn`, `sqlite3`, a **51 MB CSV file** (`1.9M` rows), or a live HTTP web server? | **Passed 4 / 4** (`51 MB` CSV + NumPy + SQLite in **`631–892 ms`**; `scikit-learn` in **`3.20 s`**; live HTTP+SQLite web app in **`110 ms`**) | **Monty failed 3 / 4** (no `numpy`, `sklearn`, `sqlite3`, or sockets; pure-Python CSV fallback was **`2.3–3.2×` slower** at `2,024 ms`). **Pyodide failed live web apps** (no threads/real sockets) and used **`771 MB` RAM** for 1 worker |
| **3** | **Fair Scores on Busy Servers & 25 AI Cheating Tricks** | Do identical AI answers get random pass/fail scores when CPUs hit 95% load? And can AI steal the answer key? | **`0.0%` score flips** under heavy server load, and **blocked `25 / 25` cheating attacks** | **Monty flipped `38.8%`** of borderline scores under load (and hung forever on `while True:` by default). **OS subprocesses flipped `27.5%`** and failed **`21 / 25`** attacks. **Raw `exec()` failed `22 / 25`** |
| **4** | **Locked-Down Servers & 150 Crashing AI Programs** | Does it run without root, Docker, or VM hardware? And what happens when 15% of AI-written C reward code crashes? | **Ran 4,096 sandboxes with zero root/Docker/network**; completed **`850 / 850` valid tasks** and cleanly caught **`150 / 150` fatal bugs in `27.1 ms`** (`0` crashes) | **Docker & Firecracker failed to start** without root daemon / `/dev/kvm`. **Shared-process C/C++ crashed on task #6**, killing the worker and losing **994 remaining tasks** |
| **5** | **10,000 Paused Worlds & 256-Way "What-If" Splitting** | How much RAM do 10,000 worlds use while paused waiting on GPUs? And how fast can 1 world split into 256 parallel tries? | **`95.4–189.7 MB` RAM** for 10,000 live worlds (**`9.32 GiB` for 1,000,000 live worlds** in `alpha.4`), and **`0.063 ms` (`63 µs`)** to fork 256 branches (`5.97 ms` to fork + run all 256 episodes) | **OS Python+SQLite needs `169 GB` RAM** for 10,000 worlds and **`7,848 ms`** for 256 branches (**1,315× slower**). **Pyodide needs `~950 GB`**. **Monty cannot run SQLite worlds** |

---

## Test 1 — Waiting on the Slowest Task (4,096 Parallel Tasks at Once)

### Why buyers care
During RL training (such as GRPO), a GPU cluster generates thousands of answers in one batch and waits for every single answer to be graded before updating the AI model. Even if most tasks finish quickly, **one slow straggler task holds up the entire GPU batch**.

### What we ran
We fired **4,096 independent grading tasks at the same time** across 16 CPU cores on the exact same machine and measured:
1. Total time until **all 4,096 tasks** finished,
2. Typical single-task speed (median) and slowest 1% (`p99`),
3. Total memory (RAM) used by the sandbox workers.

### Measured Results (`results/bench1_batch_stragglers.json`)

| Sandbox Runner | Time to Finish All 4,096 Tasks | Typical Task (Median) | Slowest 1% (`p99`) | Total RAM Used | What Happened |
|---|---|---|---|---|---|
| **Wasmer 8 (`8.0.0-alpha.4` C-API)** | **`305.2 ms`** (`0.31 s`) | **`0.12 ms`** | **`1.65 ms`** | **`26.1 MB`** | Created & destroyed 4,096 fresh, separate sandboxes in under a third of a second |
| **Pydantic Monty `1.7.0`** (16 pre-warmed workers) | `1,155.3 ms` (`1.16 s`) | `3.57 ms` | `15.98 ms` | `192.0 MB` | **3.8× slower batch** and **7.4× more RAM**, even with pre-warmed worker processes |
| **Server Pyodide** (8 Node.js Wasm workers) | `5,009.9 ms` (`5.01 s`) | `0.58 ms` | `13.07 ms` | `1,836.3 MB` (`1.84 GB`) | **16.4× slower** (`4.23 s` cold worker boot) and **70× more RAM** (`~230 MB` per Node worker) |
| **OS Process-per-Task** (`SandboxFusion` / `dify-sandbox` style) | `16,764.8 ms` (`16.8 s`, projected from 512-task burst) | `51.25 ms` | `199.19 ms` | `296.0 MB` | **55× slower**; spawning fresh OS processes creates severe CPU queue stalls |

**Plain-English takeaway:** For compiled verifiers and scoring rules, Wasmer 8 finishes a 4,096-task batch in **`0.31 seconds`** using just **`26 MB` of RAM**—fast enough that GPUs never wait on CPU grading.

---

## Test 2 — Real Python Libraries, a 51 MB Data File & a Live Web App

### Why buyers care
Lightweight Python sandboxes like Monty look fast on pure math loops, then hit a wall the moment an AI model imports real C-backed Python packages (`numpy`, `scikit-learn`, `sqlite3`), crunches a big CSV file, or talks to a simulated web API.

### What we ran
We generated a real **`50.99 MiB` financial trade CSV (`1,900,000` rows)** and ran the **exact same 4 progressively harder Python workloads** on every runner:
1. **Task A (Pure Python Math):** 20,000-step checksum loop (`result = 9952474`).
2. **Task B (51 MB CSV + NumPy + SQLite):** Parse `1.9 million` trades using native C `numpy`, compute total dollar volume and 95th-percentile trade size, store in `sqlite3`, and query the SQL summary (`[1900000, 243348922256.89, 346421.66]`). *We also tested Syrus's pure-Python fallback test in Monty to see what happens when you rewrite around missing C libraries.*
3. **Task C (Machine Learning Grader):** Train and score a `scikit-learn` `LogisticRegression` classifier (`accuracy = 0.9933`).
4. **Task D (Live Web Server + Database App):** Start a multi-threaded Python `HTTPServer` on a real TCP port backed by an in-memory `sqlite3` bookings database, send a real HTTP `GET /booking` request inside the sandbox, and verify the JSON response.

### Measured Results (`results/bench2_real_python_cliff.json`)

| Workload | Wasmer 8 (`8.0.0-alpha.4` + Cranelift, WASIX Python 3.13) | Pydantic Monty `1.7.0` | Server Pyodide (Node.js Wasm) | Unsandboxed Local Python 3.12 *(Unsafe Speed Reference)* |
|---|---|---|---|---|
| **A. Pure Python Math** | **PASS** — **`6.77 ms`** warm (`389.5 ms` cold) | **PASS** — `23.05 ms` | **PASS** — `5.11 ms` (`1,710 ms` cold boot) | **PASS** — `32.46 ms` (incl. process start) |
| **B. 51 MB CSV (`1.9M` rows) + NumPy + SQLite** | **PASS** — **`631–892 ms`** warm (`1,149 ms` cold) | **FAIL** — `No module named 'sqlite3'` / `'numpy'` *(Pure-Python fallback took **`2,024 ms`** — **2.3–3.2× slower**)* | **PASS** — `1,181 ms` warm (`1,495 ms` incl. load; **`405 MB` RAM**) | **PASS** — `513.08 ms` *(0% isolation)* |
| **C. `scikit-learn` ML Grader** | **PASS** — **`3,198 ms`** warm (`3,546 ms` cold) | **FAIL** — `No module named 'numpy'` | **PASS** — `3,728 ms` warm (`5,697 ms` incl. load; **`771 MB` RAM**) | **PASS** — `1,466 ms` *(0% isolation)* |
| **D. Live HTTP Web App + SQLite + Threads** | **PASS** — **`110.4 ms`** warm (`279.0 ms` cold) | **FAIL** — `No module named 'sqlite3'` (no sockets/threads) | **FAIL** — `RuntimeError: can't start new thread` (no real TCP server) | **PASS** — `99.59 ms` *(0% isolation)* |
| **Workloads Passed** | **4 / 4 Passed** | **1 / 4 Passed** *(+1 slow fallback)* | **3 / 4 Passed** *(771 MB RAM / worker)* | 4 / 4 *(Unsafe to run AI code)* |

**Plain-English takeaway:** Wasmer 8 is the **only isolated sandbox** in this group that runs **all four real-world Python tasks**—crunching a 51 MB file with native C `numpy` + `sqlite3` **2.3–3.2× faster** than Monty's pure-Python fallback and **faster than Pyodide**, while also running real multi-threaded HTTP + SQLite web apps that neither Monty nor Pyodide can run at all.

---

## Test 3 — Keeping Scores Fair on Busy Servers & Stopping 25 AI Cheating Tricks

### Why buyers care
1. **Noisy training scores poison RL:** If a grader uses a normal wall-clock timer (e.g., *"must finish under 30 ms"*), the **exact same AI solution** passes when the server is quiet and fails when all 16 CPU cores are busy. That feeds contradictory reward signals into the model.
2. **Smart models cheat weak sandboxes:** During RL training, models actively discover shortcuts—reading answer files in parent folders, reading environment secrets, monkey-patching `builtins`, printing fake pass tokens, or calling `sys.exit(0)`.

### What we ran
- **Part A (Score Consistency Under 95% Server Load):** Ran the exact same borderline-speed solution 80 times on an **idle server** and 80 times while **all 16 CPU cores were hammered by 20 background burner processes**. Wasmer 8 graded using an exact deterministic step budget instead of a noisy wall-clock timer.
- **Part B (25 Real AI Cheating & Escape Attacks):** Ran 25 real attacks (stealing env keys, reading `../answer_key.txt`, overwriting grader rules, Python stack-frame inspection, `gc.get_objects()` secret scraping, `sys.exit(0)`, fake stdout tokens, internet sockets, port binding, shell/subprocess/fork, parent `kill()`, symlinks, infinite `while True:` loops, stack bombs, 2 GB RAM bombs, 50 MB disk writes, and `ctypes` null-pointer crashes).

### Measured Results (`results/bench3_stability_and_cheating.json`)

#### Part A: Do Identical Answers Flip From Pass to Fail When the Server Gets Busy?

| Grader | Pass Rate on Quiet Server | Pass Rate on Busy Server (95%+ CPU) | **Unfair Score Flips (Noise)** |
|---|---|---|---|
| **Wasmer 8 (`8.0.0-alpha.4`) Deterministic Step-Budget Sandbox** | **`100.0%`** (`80 / 80`) | **`100.0%`** (`80 / 80`) | **`0.0%` flips (100% consistent)** |
| **OS Subprocess Grader** (`SandboxFusion` wall-clock timeout style) | `100.0%` (`80 / 80`) | `72.5%` (`58 / 80`) | **`27.5%` of identical answers flipped to FAIL** |
| **Pydantic Monty `1.7.0`** (wall-clock timeout rubric) | `93.8%` (`75 / 80`) | `55.0%` (`44 / 80`) | **`38.8%` of identical answers flipped to FAIL** |

#### Part B: Stopping 25 AI Reward-Hacking & Sandbox-Escape Attacks

| Sandbox Runner | Attacks Blocked | Attacks That Succeeded | Notable Weakness Caught Live |
|---|---|---|---|
| **Wasmer 8 (`8.0.0-alpha.4`) Split-Sandbox Verifier** *(zero net, read-only guest folder, answer key kept on host)* | **`25 / 25 Blocked`** | **`0`** | None — blocked every file, env, memory, network, fork, crash, and infinite-loop attack |
| **Pydantic Monty `1.7.0`** *(default config)* | `24 / 25 Blocked` *(1 hung worker)* | `0` data leaks, **1 worker hang** | **Default `Monty()` hung forever at 91% CPU on `while True: pass`** until killed externally |
| **Shared-Folder OS Subprocess Grader** *(unisolated Python worker pool)* | `4 / 25 Blocked` | **`21 Succeeded`** | AI stole env keys, read `../answer_key.txt`, overwrote `grader_rule.txt`, spoofed `sys.exit(0)` & stdout tokens, opened internet sockets, and spawned shell commands |
| **Unsafe Local Python `exec()`** (`OpenEnv UVProvider` / raw local agent style) | `3 / 25 Blocked` | **`22 Succeeded`** | AI stole secrets straight out of caller stack frames (`sys._getframe()`), crashed the worker via `ctypes`, and hung the trainer |

---

## Test 4 — Locked-Down Enterprise Servers & Surviving 150 Crashing AI Programs

### Why buyers care
1. **Enterprise GPU clusters lock down security:** Banking, healthcare, and frontier-lab Kubernetes / Slurm clusters routinely block privileged root Docker daemons and disable `/dev/kvm` virtual-machine hardware inside pods.
2. **AI-written C/physics code crashes constantly:** In Physical AI loops (like NVIDIA Eureka, where an LLM writes C/Rust reward code for robots), ~10–20% of AI-written functions contain wild pointers, divide-by-zero bugs, or infinite recursion. In shared-memory C++ engines (`EnvPool` / `PufferLib`), **one bad pointer crashes the entire multi-thousand-agent worker process**.

### What we ran
- **Part A (Locked-Down Server Check):** Tested running inside an active OS `sandbox-exec` lockdown blocking root, Docker daemons, `/dev/kvm`, system file writes, and all network access.
- **Part B (1,000 AI Physics Reward Programs with 150 Fatal Bugs):** Fed the exact same stream of **1,000 compiled robot-arm reward programs**—850 valid 200-step 3D physics scorers mixed with **150 fatal bugs** (30 out-of-bounds memory writes, 30 divide-by-zero crashes, 30 non-tail infinite stack overflows, 30 hard panics, and 30 runaway loops)—into a shared-process C/C++ runner vs. Wasmer 8 (`8.0.0-alpha.4`), while monitoring a live neighbor sandbox's memory canary (`0xCAFEBABE`).

### Measured Results (`results/bench4_locked_servers_and_crashes.json`)

#### Part A: Locked-Down Non-Root Server Compatibility

| Runner | Runs Without Root Daemon or VM Hardware? | Measured Result |
|---|---|---|
| **Wasmer 8 (`8.0.0-alpha.4` Pure Userspace Engine)** | **YES (`PASS`)** | Ran **4,096 isolated sandboxes in `326.7 ms`** inside strict OS network-denied, non-root lockdown |
| **Docker Container** (`docker run`) | **NO (`FAIL`)** | Failed — requires privileged Docker daemon (blocked in unprivileged Kubernetes/Slurm pods) |
| **Firecracker MicroVM** | **NO (`FAIL`)** | Failed — requires `/dev/kvm` hardware virtualization device |

#### Part B: Surviving 1,000 AI-Generated Programs (150 With Fatal Crashes)

| Runner | Valid Programs Completed | Fatal Bugs Cleanly Caught | Worker Crashes | Neighbor Memory Corrupted | Total Time |
|---|---|---|---|---|---|
| **Wasmer 8 (`8.0.0-alpha.4` Isolated Sandboxes)** | **`850 / 850` (100%)** | **`150 / 150` (100%)** | **`0`** | **`0 bytes`** (canary intact) | **`27.10 ms`** (`0.086 ms` avg recovery per crash) |
| **Shared-Process Native C/C++** (`EnvPool` / `PufferLib` style) | `6 / 850` (`0.7%`) | `0 / 150` | **`1 fatal crash`** (`SIGTRAP` / `SIGSEGV`) | Entire process died | Died at `55.5 ms` — **lost 994 remaining tasks** |

---

## Test 5 — Holding 10,000 Paused Worlds Open & Splitting Into 256 "What-If" Branches

### Why buyers care
1. **Idle worlds eat terabytes of RAM:** In multi-step agent training, 10,000 environments sit **paused for 5–20 seconds** waiting for the GPU to decide the agent's next move. If each paused environment takes 100–200 MB (like Docker or Pyodide), 10,000 paused worlds require **1–2 terabytes of RAM**.
2. **Tree-search RL needs instant "what-if" branching:** When an agent reaches a tricky step, copying that exact live world into **16, 64, or 256 parallel branches** to test different moves dramatically speeds up learning—provided branching takes microseconds instead of seconds.

### What we ran
1. Booted and held **10,000 live stateful 3D robot workcells** simultaneously in `Wasmer 8.0.0-alpha.4` C-API (and verified **1,000,000 live concurrent worlds** in `Wasmer 8.0.0-alpha.4` Rust Engine with `Dynamic` memory), comparing real measured RAM against 40 live paused OS Python+SQLite processes, Pyodide workers, and Monty snapshots.
2. Advanced a live world mid-episode, **branched (`forked`) its live state into `2`, `16`, `64`, and `256` independent worlds**, and executed a different action inside every single branch.

### Measured Results (`results/bench5_paused_worlds_and_branching.json` & `v8_alpha4_1m_check.json`)

| Runner | RAM for **10,000** Live Paused Worlds | Time to Split + Step **16** Branches | Time to Split + Step **64** Branches | Time to Split + Step **256** Branches | Supports SQLite / C Extensions? |
|---|---|---|---|---|---|
| **Wasmer 8 (`8.0.0-alpha.4`, Dynamic Memory — Verified at 1,000,000 Live Worlds)** | **`95.4 MB`** *(9.32 GiB for **1,000,000** live worlds!)* | **`0.39 ms`** *(fork alone: `3.0 µs`)* | **`1.52 ms`** *(fork alone: `12.3 µs`)* | **`5.97 ms`** *(fork alone: **`63.2 µs`**)* | **Yes** *(Compiled Wasm branches today; full WASIX Python+SQLite branching via upcoming `wlk-checkpoint`)* |
| **Wasmer 8 (`8.0.0-alpha.4`, Default C-API)** | **`189.7 MB`** *(booted 10,000 in `165 ms`)* | **`0.39 ms`** | **`1.52 ms`** | **`5.97 ms`** | **Yes** *(caps at `16,320` instances/process unless Dynamic memory is set)* |
| **Pydantic Monty `1.7.0`** (`dump` + `load_session`) | `137.4 MB` *(if saved as dead byte blobs; `120 GB` if kept as live workers)* | `3.57 ms` | `19.08 ms` | `79.94 ms` (**13.4× slower**) | **No** (`ModuleNotFoundError: No module named 'sqlite3'`) |
| **OS Python + SQLite Processes** | **`168,961 MB` (`169 GB`)** *(measured `16.9 MB` × 10k)* | `479.1 ms` | `1,962.0 ms` | `7,848.0 ms` (**1,315× slower**) | **Yes** |
| **Server Pyodide / Docker Containers** | **`~950 GB – 1.2 TB`** | Seconds | Tens of seconds | Minutes / OOM | Partial (Pyodide) / Yes (Docker) |

---

## 3 Important Engineering Findings on Wasmer `8.0.0-alpha.4` (For Syrus & Engineering)

Testing `wasmer-engine v8.0.0-alpha.4` (released December 15, 2026) alongside `wasmer-next` surfaced three high-impact engineering takeaways:

1. **`v8.0.0-alpha.4` Passes the 1,000,000-Sandbox Stress Test Bit-for-Bit:**  
   With `Dynamic` memory tunables (including today's `#176` large Dynamic memory fix in `alpha.4`), `wasmer-engine 8.0.0-alpha.4` booted **1,000,000 live concurrent 3D robot sandboxes in `2.13 s`** (`470,190` sandboxes/sec) using **`9.32 GiB` total RAM (`9.75 KiB` per sandbox)**, passed out-of-bounds Wasm trap checks, and produced the **exact same 64-bit deterministic hash (`0x42bdf7fcc3a57748`, `252,121` solved)** across all 1,000,000 sandboxes as Wasmer 7 and `alpha.2`.
2. **Quick 3–8× Speed Win in `wasmer-next` CLI — Default `Cranelift` Ahead of `Singlepass`:**  
   When `wasmer-next` is built with `cranelift` and `singlepass` (without LLVM), `wasmer run python/python` defaulted to **`Singlepass`**, taking `2,148 ms` on the 51 MB NumPy+SQLite benchmark and `24,718 ms` on `scikit-learn`. Passing **`--cranelift`** cut those times to **`631–892 ms` (`3.4×` faster)** and **`3,198 ms` (`7.7×` faster)**. Making `Cranelift` the default CLI compiler whenever `LLVM` is absent will make Wasmer 8 Python feel `3–8×` faster out of the box.
3. **Where Compiled Wasm vs. Full WASIX Python Stand Today (Honest Buyer Scope):**  
   - **Ready to sell today on Wasmer 8:** High-density compiled verifiers/simulations (`1M` live worlds, `63 µs` 256-way branching), locked-down non-root Kubernetes/Slurm execution, and full single-task WASIX Python 3.13 + `numpy` + `scipy` + `scikit-learn` + `sqlite3` + live HTTP socket apps.
   - **Two small unlocks next:** (a) Auto-enable `MemoryStyle::Dynamic` for small bounded modules (`<= 64 MiB`) in the C/Python SDKs to lift the `16,320`-sandbox virtual-address ceiling per process; and (b) wire Wizer warm Python startup + `wlk-checkpoint` so full CPython + SQLite apps get the same sub-millisecond startup and 256-way branching as compiled Wasm worlds.

---

## Reproducing All 5 Benchmarks

Every script and raw JSON output lives in this folder (`Track A/wasmer-rl-bench/`):
- `run_all.sh` — Runs all 5 benchmarks sequentially on Wasmer 8 (`8.0.0-alpha.4`).
- `bench1_batch_stragglers.py` → `results/bench1_batch_stragglers.json`
- `bench2_real_python_cliff.py` + `pyodide_helper.cjs` → `results/bench2_real_python_cliff.json`
- `bench3_stability_and_cheating.py` → `results/bench3_stability_and_cheating.json`
- `bench4_locked_servers_and_crashes.py` → `results/bench4_locked_servers_and_crashes.json`
- `bench5_paused_worlds_and_branching.py` → `results/bench5_paused_worlds_and_branching.json`
