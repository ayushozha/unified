#!/bin/bash
# Replay the combined-build controls on this Mac in a fresh output directory.
set -euo pipefail
umask 077
archive=$(cd "${1:-$HOME/.local/share/unified-ci/perf-2026-12-29}" && pwd)
record=$(cd "$(dirname "$0")" && pwd)/02-experiment-and-benchmark.json
run=$(mktemp -d "$(dirname "$archive")/INT-02s.XXXXXXXX")
printf 'New evidence directory %s\n' "$run"
cd "$run"
mkdir -p raw/python logs/runs reports sources tools
cp "$archive/tools/"{serial,score,language-compare,language-control,text-density,text-memory}.py tools/
cp "$archive/sources/language-control.json" sources/
cp "$archive/raw/python/"binary-{formatted,language}.json raw/python/
cp "$archive/raw/python/monty17-matrix1-monty.jsonl" raw/python/
ln -s "$archive/sdk" sdk
ln -s "$archive/raw/python/monty" raw/python/monty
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
python3.14 -B tools/language-compare.py monty17 formatted language monty18
python3.14 -B tools/text-density.py language language
