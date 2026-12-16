#!/usr/bin/env bash
# Reuse B2's pinned optimized/threaded/TLS recipe; only the embedding crate changes.
set -euo pipefail
cd "$(dirname "$0")/../../../../.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target/b8-browser}"
export WASIX_BROWSER_PACKAGE=wasix-runtime
export WASIX_BROWSER_EXAMPLE=browser-facade
export WASIX_BROWSER_FEATURES=browser,wasix1
host_root="wlk/crates/host"
WASIX_BROWSER_WORKSPACE="$PWD" bash "$host_root/tests/browser/build.sh"
out="$CARGO_TARGET_DIR/browser"
mkdir -p "$out/memory"
cp lib/wasix/exec/src/memory/{client,copy-worker,operations}.js "$out/memory/"
cp lib/wasix/runtime/tests/browser/{fixture-adapter,io-driver}.js "$out/"
cp lib/wasix/runtime/tests/browser/index.html "$out/"

cp lib/wasix/v1-adapter/src/http/fetch-driver.js "$out/http-fetch-driver.js"
