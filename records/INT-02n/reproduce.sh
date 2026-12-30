#!/bin/bash
# Stage the original three-way WASIX controls in a fresh local directory.
set -euo pipefail
umask 077
archive=$(cd "${1:-$HOME/.local/share/unified-ci/perf-2026-12-29}" && pwd)
record=$(cd "$(dirname "$0")" && pwd)/02-experiment-and-benchmark.json
run=$(mktemp -d "$(dirname "$archive")/INT-02n.XXXXXXXX")
printf 'New evidence directory %s\n' "$run"
cd "$run"
mkdir -p raw/python logs/runs reports tools
cp "$archive/tools/"{serial,score,import_phases,scope-controls,scope-stats}.py tools/
cp "$archive/raw/python/"binary-{jointfinal,scope2,scope3}.json raw/python/
ln -s "$archive/sdk" sdk
python3.14 -B - "$record" <<'PY'
from hashlib import sha256
import json
from pathlib import Path
import sys

files = json.loads(Path(sys.argv[1]).read_text())["provenance"]["input_sha256"]
for path, expected in files.items():
    if sha256(Path(path).read_bytes()).hexdigest() != expected:
        raise SystemExit(f"Different control driver or manifest at {path}")
PY
python3.14 -B tools/scope-stats.py
