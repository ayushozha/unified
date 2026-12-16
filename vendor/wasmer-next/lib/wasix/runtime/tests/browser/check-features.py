#!/usr/bin/env python3
"""Fail if a browser runtime acquires a native backend/runtime dependency."""
import os
import pathlib
import subprocess

root = pathlib.Path(__file__).resolve().parents[5]
result = subprocess.run([
    'nice', '-n', '19', 'taskset', '-c', os.environ.get('WASIX_BROWSER_CPUS', '4-7'), 'cargo', 'tree', '--locked',
    '-p', 'wasix-runtime', '--target', 'wasm32-unknown-unknown', '--no-default-features',
    '--features', 'browser,wasix1', '-e', 'normal', '--prefix', 'none', '--format', '{p} [{f}]',
], cwd=root, check=True, capture_output=True, text=True)
features = {}
for line in result.stdout.splitlines():
    if line.strip():
        package = line.split()[0]
        listed = line[line.index('[') + 1:line.index(']')] if '[' in line else ''
        features.setdefault(package, set()).update(feature for feature in listed.split(',') if feature)
packages = set(features)
forbidden = {'tokio', 'mio', 'wasmer-vm', 'wasmer-compiler-cranelift',
             'wasmer-compiler-singlepass', 'wasmer-compiler-llvm', 'wlk-vnet-host'}
assert not packages & forbidden, 'native browser dependencies: ' + ', '.join(sorted(packages & forbidden))
# The engine's JavaScript backend depends on `wasmer-compiler` for its types. These
# features are what would bring a compiler or a translator with it.
compiling = features.get('wasmer-compiler', set()) & {'compiler', 'translator', 'static-artifact-create'}
assert not compiling, 'wasmer-compiler features in the browser runtime: ' + ', '.join(sorted(compiling))
print(result.stdout, end='')
print('PASS: no native runtime, reactor or compiler backend in the browser runtime graph')
