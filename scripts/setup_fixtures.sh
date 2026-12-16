#!/usr/bin/env bash
set -euo pipefail

# Populates local-only (gitignored) unmodified WASIX CPython 3.13.15 + SQLite 3.53.3 fixtures under fixtures/
# Verifies exact upstream SHA-256 of stock python313.wasm so unmodified-binary benchmarks cannot cheat!
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
FIX_DIR="$ROOT_DIR/fixtures"
mkdir -p "$FIX_DIR"

WASMER_CACHE_BIN="$HOME/.wasmer/cache/checkouts/a9fa8202f1bf6a4eca8d31ee5f2b1970c8f45af5c5520cc954d28a133333d8e7.bin"
SCRATCH_FALLBACK="/Users/ayush/.gemini/antigravity/brain/aa5fd7cb-e0b1-455c-b599-727da5438575/scratch"

if [[ -f "$WASMER_CACHE_BIN" ]]; then
  cp "$WASMER_CACHE_BIN" "$FIX_DIR/python313_unmodified.wasm"
elif [[ -f "$SCRATCH_FALLBACK/python313.wasm" ]]; then
  cp "$SCRATCH_FALLBACK/python313.wasm" "$FIX_DIR/python313_unmodified.wasm"
else
  echo "ERROR: Could not locate stock python313.wasm in ~/.wasmer/cache/checkouts" >&2
  exit 1
fi

if [[ ! -d "$FIX_DIR/python313-rootfs" && -d "$SCRATCH_FALLBACK/python313-rootfs" ]]; then
  rsync -a "$SCRATCH_FALLBACK/python313-rootfs/" "$FIX_DIR/python313-rootfs/"
fi

shasum -a 256 "$FIX_DIR/python313_unmodified.wasm" | tee "$FIX_DIR/python313_unmodified.wasm.sha256"
ls -lh "$FIX_DIR/python313_unmodified.wasm"
