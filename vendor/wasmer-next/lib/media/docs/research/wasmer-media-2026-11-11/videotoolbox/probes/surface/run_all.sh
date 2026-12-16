#!/bin/sh
# Builds and runs the "surface" probes. Usage: run_all.sh <scratch dir>
# Build outputs and logs go to the scratch directory, never into the repository.
# Each probe finishes in well under two minutes and leaves no process running.
# No audio, no capture, no network, no model download.
set -u
P="$(cd "$(dirname "$0")" && pwd)"
S="${1:?usage: run_all.sh <scratch dir>}"
SDK_HEADERS="${SDK_HEADERS:-/Library/Developer/CommandLineTools/SDKs/MacOSX27.0.sdk/System/Library/Frameworks/VideoToolbox.framework/Headers}"
FW="-framework Foundation -framework VideoToolbox -framework CoreMedia -framework CoreVideo -framework CoreFoundation"
mkdir -p "$S/gen" "$S/out"

python3 -I "$P/gen_keys.py" "$SDK_HEADERS" "$S/gen"

build() { clang -fobjc-arc -O1 -Wall -Wno-unused-parameter -I"$S/gen" -I"$P" "$P/$1.m" -o "$S/$1" $FW $2; }
run()   { ( cd "$S" && "./$1" $2 > "$S/out/$1.log" 2>&1; echo "$1 exit=$?" ); }

build p1_props "" && run p1_props "$S/out"
build p1c_hdr_encode_tags "" && run p1c_hdr_encode_tags ""
build p2_decode_api "" && run p2_decode_api ""
build p3_transfer "-framework CoreGraphics" && run p3_transfer ""
build p4_frameproc "-framework Metal" && run p4_frameproc ""
build p5_encode_api "" && run p5_encode_api ""

# Expected to abort (exit 134) on macOS 27.0 build 26A428: see the report, section 1.2.
clang -O0 -g "$P/p1b_rotation_props_crash.m" -o "$S/p1b_rotation_props_crash" -framework Foundation -framework VideoToolbox -framework CoreFoundation \
  && ( "$S/p1b_rotation_props_crash" > "$S/out/p1b_rotation_props_crash.log" 2>&1; echo "p1b_rotation_props_crash exit=$?" )
