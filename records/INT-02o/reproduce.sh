#!/bin/bash
# Use this Mac's archived drivers and packages with fresh output files.
set -euo pipefail
umask 077
archive=$(cd "${1:-$HOME/.local/share/unified-ci/perf-2026-12-29}" && pwd)
record=$(cd "$(dirname "$0")" && pwd)/02-experiment-and-benchmark.json
run=$(mktemp -d "$(dirname "$archive")/INT-02o.XXXXXXXX")
printf 'New evidence directory %s\n' "$run"
cd "$run"
mkdir -p raw/python logs/runs reports tools
cp "$archive/tools/"{serial,score,list-density,list-session-driver,list-session-score}.py tools/
cp "$archive/raw/python/"{measure-density,measure-density-list}.py raw/python/
cp "$archive/raw/python/"binary-{jointfinal,state}.json raw/python/
ln -s "$archive/sdk" sdk
ln -s "$archive/tools/observer" tools/observer
python3.14 -B - "$record" <<'PY'
from hashlib import sha256
import json
from pathlib import Path
import sys

files = json.loads(Path(sys.argv[1]).read_text())["provenance"]["input_sha256"]
for path, expected in files.items():
    if sha256(Path(path).read_bytes()).hexdigest() != expected:
        raise SystemExit(f"Different driver or manifest at {path}")
PY
python3.14 -B tools/list-density.py density-state list 32 monty17 jointfinal state monty18 --rounds 6 --wasm-lists state
python3.14 -B tools/list-session-score.py state
