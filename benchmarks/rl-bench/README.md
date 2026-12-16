# Wasmer 8 RL Bench (`v8.0.0-alpha.4`)

Plain-English, reproducible benchmark suite testing **Wasmer 8 (`wasmer-engine v8.0.0-alpha.4` + `wasmer-next` WLK `0.0.2`)** against real installed competitors (`Pydantic Monty 1.7.0`, `Server Pyodide 314.0.8`, `OS Process Pools`, `Shared-Process Native C/C++`, `Docker`, `Firecracker`, and `Unsandboxed Local Python 3.12`).

## What Is Inside

1. **`bench1_batch_stragglers.py`** — **Waiting on the Slowest Task:** Runs 4,096 parallel grading tasks at once and measures when the very last task finishes + total RAM.
2. **`bench2_real_python_cliff.py`** — **Real Python Libraries & 51 MB Data:** Tests pure math, a `50.99 MiB` (`1.9M`-row) financial CSV with `numpy` + `sqlite3`, `scikit-learn` ML grading, and a live multi-threaded HTTP + SQLite web server inside the sandbox.
3. **`bench3_stability_and_cheating.py`** — **Score Consistency & 25 AI Cheating Tricks:** Measures pass/fail score flips when the server is 95% busy, and tests 25 reward-hacking and sandbox-escape attacks.
4. **`bench4_locked_servers_and_crashes.py`** — **Locked-Down Servers & 150 Crashing AI Programs:** Tests non-root/no-daemon/no-network execution and feeds 1,000 AI physics reward programs (150 with fatal pointer/divide-by-zero/stack-overflow bugs) into Wasmer 8 vs. shared-process native C.
5. **`bench5_paused_worlds_and_branching.py`** — **10,000 Paused Worlds & 256-Way Branching:** Measures RAM for 10,000 (and 1,000,000) live paused stateful worlds and time to split a mid-episode world into 2, 16, 64, and 256 parallel branches.

## Read the Results

- Full plain-English report: [Wasmer-8-RL-Bench-Report.md](Wasmer-8-RL-Bench-Report.md)
- Visual HTML scorecard: [Wasmer-8-RL-Bench.html](Wasmer-8-RL-Bench.html)
- Raw measured JSON outputs: `results/bench1_*.json` through `results/bench5_*.json`

## Re-run Everything

```bash
bash run_all.sh
```
