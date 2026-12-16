#!/usr/bin/env bash
##MappedDirectory: .:/t
##CurrentDirectory: /t
##ExpectedStdout: spawn child cwd checks passed
set -euo pipefail

mkdir -p chdir/bin
$CC main.c -o main
$CC child.c -DCHILD_EXIT=10 -o tool
$CC child.c -DCHILD_EXIT=11 -o chdir/tool
$CC child.c -DCHILD_EXIT=12 -o chdir/bin/tool
printf 'not a wasm module\n' > invalid
chmod +x tool chdir/tool chdir/bin/tool invalid
