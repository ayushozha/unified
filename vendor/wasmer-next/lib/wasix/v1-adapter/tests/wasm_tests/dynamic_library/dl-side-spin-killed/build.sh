#!/usr/bin/env bash
# A child that `dlopen`s `libside.so` and spins in it, on its main thread and on a second
# thread, dies of SIGKILL: the engine interrupts side-module code as it does the main module's.
##MappedDirectory: .:/t
##CurrentDirectory: /t
##ExpectedStdout: side: signaled=1 sig=9
set -euo pipefail

export WASIXCC_WASM_EXCEPTIONS=1
export WASIXCC_PIC=1

$CC side.c -o libside.so -Wl,-shared
$CC main.c -o main -Wl,-pie
