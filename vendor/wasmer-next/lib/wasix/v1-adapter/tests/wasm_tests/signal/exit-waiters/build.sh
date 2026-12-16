#!/usr/bin/env bash

##AbstractConfig: base
##SkipEngine:V8:SharedMemoryOps are not supported yet

##Config: atomic-signal:base
##Args: atomic-signal
##ExpectedStdout: signal handled before atomic notify

##Config: exit:base
##Args: exit
##ExpectedStdout: exiting with read and futex waiters
##ExpectedExitCode: 37

set -euo pipefail

"$CC" -pthread main.c -o main
