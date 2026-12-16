#!/usr/bin/env bash
set -euo pipefail

export PATH="$HOME/.cargo/bin:$PATH"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PY_BIN="/Users/ayush/.gemini/antigravity/brain/aa5fd7cb-e0b1-455c-b599-727da5438575/scratch/bench-py/.venv/bin/python"

echo "=== [1/3] Building Wasmer 8 OmniWorld Engine (wasmer-engine 17118add9a) ==="
(cd "$ROOT_DIR/engine" && cargo +nightly build --release)

echo "=== [2/3] Running Unified Wasmer 8 OmniWorld Experiment (Stages 1..4) ==="
"$ROOT_DIR/engine/target/release/wasmer8-omniworld"

echo "=== [3/4] Running Competitor Ceiling Tests & Native Python 2x2 RL Baselines (Cells A & C) ==="
"$PY_BIN" "$ROOT_DIR/competitors_bench.py"

echo "=== [4/4] Building Interactive HTML Dashboard ==="
"$PY_BIN" "$ROOT_DIR/build_dashboard.py"

echo "=== ALL OMNIWORLD EXPERIMENTS COMPLETE ==="
ls -lh "$ROOT_DIR/results/"
