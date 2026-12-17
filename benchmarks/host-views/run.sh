#!/bin/sh
# ENG-19 reproduction: build, then run every timed suite one at a time under the shared lock.
# Competitors come from ~/.local/share/unified-ci/eng-19-2026-12-17 (see README.md).
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
TOOLS=${ENG19_TOOLS:-$HOME/.local/share/unified-ci/eng-19-2026-12-17}
OUT=${1:-$ROOT/records/ENG-19/raw}
LOCK=${ENG19_LOCK:-$HOME/.local/share/unified-ci/timing.lock}
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$TOOLS/target-bench}
mkdir -p "$OUT"
cargo +nightly build --release --manifest-path "$HERE/Cargo.toml"
"$TOOLS/venv/bin/python" -c "import sys, wasmtime; open(sys.argv[2], 'wb').write(wasmtime.wat2wasm(open(sys.argv[1]).read()))" "$HERE/guest.wat" "$OUT/guest.wasm"
lockf -k "$LOCK" "$CARGO_TARGET_DIR/release/eng19-host-views" --out "$OUT/wasmer-host-views.json"
lockf -k "$LOCK" "$TOOLS/venv/bin/python" "$HERE/competitors.py" "$OUT/competitors-python.json"
lockf -k "$LOCK" node "$HERE/competitors_node.mjs" "$OUT/guest.wasm" "$TOOLS/node/node_modules/pyodide" "$OUT/competitors-node.json"
python3 "$HERE/assemble.py" "$OUT" "$ROOT/records/ENG-19/02-experiment-and-benchmark.json"
