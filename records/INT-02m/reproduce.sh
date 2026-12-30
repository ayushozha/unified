#!/bin/bash
# Reuse this Mac's frozen SDKs and original drivers. Keep all new outputs separate.
set -euo pipefail
umask 077
archive=$(cd "${1:-$HOME/.local/share/unified-ci/perf-2026-12-29}" && pwd)
run=$(mktemp -d "$(dirname "$archive")/INT-02m.XXXXXXXX")
printf 'New evidence directory %s\n' "$run"
cd "$run"
mkdir -p raw/python logs/runs reports tools sources
cp "$archive/tools/"{serial,score,list-compare,list-control,list-trials,list-guest}.py tools/
cp "$archive/sources/list-control.json" sources/
cp "$archive/raw/python/main-matrix1-full.jsonl" raw/python/
cp "$archive/raw/python/"binary-{main,listmain,pyfast,listfast}.json raw/python/
ln -s "$archive/sdk" sdk
ln -s "$archive/tools/observer" tools/observer
ln -s "$archive/sources/monty" raw/python/monty
python3.14 -B tools/list-compare.py monty17 pyfast listfast monty18
python3.14 -B tools/list-trials.py monty17 main listmain pyfast listfast monty18
