#!/usr/bin/env bash
set -euo pipefail

DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PY="/Users/ayush/.gemini/antigravity/brain/aa5fd7cb-e0b1-455c-b599-727da5438575/scratch/bench-py/.venv/bin/python"

echo "=== [1/5] Test 1: 4,096 Parallel Tasks & Slowest-Task Stall (Wasmer 8.0.0-alpha.4) ==="
"$PY" "$DIR/bench1_batch_stragglers.py"

echo "=== [2/5] Test 2: Real Python Libraries, 51 MiB CSV & Live Web+DB App (Wasmer 8.0.0-alpha.4) ==="
"$PY" "$DIR/bench2_real_python_cliff.py"

echo "=== [3/5] Test 3: Busy-Server Score Stability & 25 AI Cheating Attacks (Wasmer 8.0.0-alpha.4) ==="
"$PY" "$DIR/bench3_stability_and_cheating.py"

echo "=== [4/5] Test 4: Locked-Down Servers & 1,000 Buggy AI Programs (Wasmer 8.0.0-alpha.4) ==="
"$PY" "$DIR/bench4_locked_servers_and_crashes.py"

echo "=== [5/5] Test 5: 10,000 Paused Worlds RAM & 256-Way Branching (Wasmer 8.0.0-alpha.4) ==="
"$PY" "$DIR/bench5_paused_worlds_and_branching.py"

echo "=== All 5 Wasmer 8.0.0-alpha.4 benchmarks completed. Results saved in $DIR/results/ ==="
