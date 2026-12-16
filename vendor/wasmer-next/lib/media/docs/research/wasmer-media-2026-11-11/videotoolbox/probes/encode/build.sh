#!/bin/sh
# Builds one probe (or all of them) into an output directory OUTSIDE the repository.
#   usage: build.sh OUTDIR [probe-name ...]      e.g.  build.sh /tmp/vt-encode p3_config
# Uses the system clang and only system frameworks. Nothing is installed and nothing is left running.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=${1:?usage: build.sh OUTDIR [probe ...]}; shift || true
mkdir -p "$OUT"
[ $# -eq 0 ] && set -- p1_inventory p2_output p3_config p4_input p5_backpressure p6_throughput p7_limits p8_roundtrip
for p in "$@"; do
  /usr/bin/clang -O2 -fno-objc-arc -Wall -Wno-unused-function -o "$OUT/$p" "$HERE/$p.m" \
    -framework Foundation -framework VideoToolbox -framework CoreMedia -framework CoreVideo \
    -framework CoreFoundation -framework IOSurface
done
