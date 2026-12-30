#!/bin/bash
# Use the frozen binaries and a fresh sibling directory to retain all old results.
set -euo pipefail
umask 077
bundle=${UNIFIED_PERF_ROOT:-"$HOME/.local/share/unified-ci/perf-2026-12-29"}
bundle=$(cd "$bundle" && pwd)
record=$(cd "$(dirname "$0")" && pwd)
python3.14 -B - "$bundle" "$record" <<'PY'
import hashlib
import json
import sys
from pathlib import Path

bundle, record = map(Path, sys.argv[1:])
spec = json.loads((record / "02-experiment-and-benchmark.json").read_text())
for rel, expected in spec["inputs_sha256"].items():
    with (bundle / rel).open("rb") as handle:
        actual = hashlib.file_digest(handle, "sha256").hexdigest()
    if actual != expected:
        raise SystemExit(f"Changed input: {rel}")
print("Verified runner scripts, manifests, checked guest outputs and diagnostic manifests.")
PY
if [[ ${1:-} == --check-inputs ]]; then exit 0; fi
run=$(mktemp -d "$(dirname "$bundle")/rt-01o-replay.XXXXXX")
mkdir -p "$run"/{tools,logs/runs,raw,reports}
ln -s "$bundle/bin" "$run/bin"
ln -s "$bundle/sources" "$run/sources"
cp "$bundle"/tools/{criterion_rows.py,engine_suite.py,mem_offsets.rs,mem_result.rs,memory-compare.sh,memory-grid.py,memory-results.py,qa-record.py,score.py,serial.py,table-engine.py} "$run/tools/"
printf 'Fresh run in %s\n' "$run"
cd "$run"
bash tools/memory-compare.sh repeat alpha5 alpha4 unified memsolo best readcold
python3.14 -B tools/memory-grid.py alpha5 alpha4 unified memsolo best readcold

python3.14 -B tools/memory-results.py
