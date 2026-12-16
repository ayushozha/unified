#!/usr/bin/env bash
##BuildEnv: WASIXCC_WASM_EXCEPTIONS=no
##ExpectedStdout: parent handled SIGUSR1, child exited 23

set -euo pipefail

"$CC" main.c -o main
