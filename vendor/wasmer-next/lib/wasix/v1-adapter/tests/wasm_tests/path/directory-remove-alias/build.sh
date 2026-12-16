#!/usr/bin/env bash
# Mount the same backing directory at both guest paths.
# See <https://github.com/wasmerio/wasmer/pull/6990>.

##AbstractConfig: base
##MappedDirectory: shared:/left
##MappedDirectory: shared:/right
##ExpectedStdout: directory remove case passed

##Config: stale-cache:base
##Args: stale-cache

##Config: uncached-target:base
##Args: uncached-target

##Config: nonempty:base
##Args: nonempty

##Config: retry:base
##Args: retry

##Config: file:base
##Args: file

##Config: symlink:base
##Args: symlink

##Config: symlink-trailing-slash:base
##Args: symlink-trailing-slash

##Config: intermediate-symlink:base
##Args: intermediate-symlink

##Config: missing:base
##Args: missing

set -euo pipefail

"$CC" main.c -o main
mkdir -p shared
