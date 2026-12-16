#!/bin/sh
# Build one probe (or all) into the scratch directory. Usage: build.sh <out-dir> [probe-name ...]
set -e
SRC="$(cd "$(dirname "$0")" && pwd)"
OUT="$1"; shift
mkdir -p "$OUT/bin"
[ $# -eq 0 ] && set -- $(cd "$SRC" && ls *.m | sed 's/\.m$//')
for p in "$@"; do
  /usr/bin/clang -O2 -fobjc-arc -Wall -Wno-unused-function -Wno-four-char-constants -Wno-multichar -Wno-deprecated-declarations \
    -I"$SRC" "$SRC/$p.m" -o "$OUT/bin/$p" \
    -framework Foundation -framework VideoToolbox -framework CoreMedia -framework CoreVideo -framework IOSurface -framework CoreFoundation
  echo "built $OUT/bin/$p"
done
