#!/usr/bin/env bash
##ExpectedStdout: 0
##UnixOnly: true
##MappedDirectory: $temp:/outside-dir
##ExpectedFile: ../outside-dir/secret.txt:outside-secret
##ExpectedFile: ../outside-secret.txt:outside-secret
set -eu

$CC main.c -o main

# This directory is mounted into the guest; its parent is not. Plant host
# files next to the mount and symlinks in it that point at them, with relative
# (`..`) and absolute host targets, plus one link that stays inside.
outside="$(cd .. && pwd)"
rm -rf d1 d2 "$outside/outside-dir" "$outside/outside-secret.txt"
mkdir -p d1 d2 "$outside/outside-dir"
printf 'Symlink test' > d2/test.txt
printf 'outside-secret' > "$outside/outside-dir/secret.txt"
printf 'outside-secret' > "$outside/outside-secret.txt"
ln -s ../d2 d1/d2l
ln -s ../../outside-dir d1/outside
ln -s ../../../../../../../../outside-dir d1/up
ln -s outside d1/chain
ln -s ../../outside-secret.txt d1/outside-file
ln -s "$outside/outside-dir" d1/abs-dir
ln -s "$outside/outside-secret.txt" d1/abs-file
