#!/bin/bash
# Replay the two alternating passes with the original frozen drivers in a fresh folder.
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
    actual = hashlib.sha256((bundle / rel).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"Changed input: {rel}")
print("Verified manifests, checked guest results and runner scripts.")
PY
if [[ ${1:-} == --check-inputs ]]; then exit 0; fi
run=$(mktemp -d "$(dirname "$bundle")/rt-01-replay.XXXXXX")
mkdir -p "$run"/{tools,logs/runs,raw,reports}
ln -s "$bundle/bin" "$run/bin"
ln -s "$bundle/sources" "$run/sources"
cp "$bundle"/tools/{scaling-score.py,compile_scaling.rs,engine_suite.py,qa-record.py,score.py,serial.py,criterion_rows.py} "$run/tools/"
printf 'Fresh run in %s\n' "$run"
cd "$run"
vm_stat > raw/width-vm-before.txt
python3.14 -B tools/engine_suite.py repeat alpha5 jointfinal widthok stable76 --drivers compile --passes 1,2 --warm 0.5 --duration 2 --samples 40 --filter 'small_benches/|medium_benches/exec/cranelift/argon2'
python3.14 -B tools/score.py engine repeat jointfinal widthok 2
python3.14 -B tools/score.py engine repeat alpha5 widthok 2
python3.14 -B tools/score.py engine repeat stable76 widthok 2
python3.14 -B tools/qa-record.py repeat
vm_stat > raw/width-vm-after.txt
vm_stat > raw/scaling-vm-before.txt
python3.14 -B tools/scaling-score.py scaling jointfinal alpha5 widthok
vm_stat > raw/scaling-vm-after.txt
