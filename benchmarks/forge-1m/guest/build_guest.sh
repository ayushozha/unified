#!/bin/sh
set -eu
DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
ZIG_PY="${ZIG_PY:-/Users/ayush/Desktop/01 Wasmer/website-gtm-2026-12-15/arena-bench/.venv/bin/python}"
"$ZIG_PY" -m ziglang cc \
  -target wasm32-freestanding \
  -O3 -msimd128 -ffp-contract=off \
  -nostdlib \
  -Wl,--no-entry \
  -Wl,--export=episode \
  -Wl,--export-memory \
  -Wl,--initial-memory=65536 \
  -Wl,--max-memory=65536 \
  -Wl,-z,stack-size=4096 \
  "$DIR/forge_arm.c" \
  -o "$DIR/forge_arm.wasm"
ls -lh "$DIR/forge_arm.wasm"
