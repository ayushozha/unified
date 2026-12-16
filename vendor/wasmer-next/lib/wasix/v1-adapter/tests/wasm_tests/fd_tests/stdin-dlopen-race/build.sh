#!/usr/bin/env bash
##ExpectedStdout: reader_ready
##ExpectedStdout: dlopen_succeeded_after_reader_ready
##ExpectedStdout: side_value=42
##ExpectedStdout: sequence_ok
set -euo pipefail

export WASIXCC_WASM_EXCEPTIONS=1
export WASIXCC_PIC=1

$CC side.c -o libside.so -Wl,-shared
$CC main.c -o main -Wl,-pie
