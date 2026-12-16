#!/usr/bin/env bash
set -euo pipefail

# Extracts the 100% unmodified stock `python313.wasm` atom directly from the upstream `.webc` checkout
# and verifies its exact SHA-256 (`3fc48792e8f667333a6397fd9ce6961a5a76cd69160c5af6af074a32c0baf3f4`).
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
FIX_DIR="$ROOT_DIR/fixtures"
mkdir -p "$FIX_DIR"

WEBC_BIN="$HOME/.wasmer/cache/checkouts/a9fa8202f1bf6a4eca8d31ee5f2b1970c8f45af5c5520cc954d28a133333d8e7.bin"
SCRATCH_FALLBACK="/Users/ayush/.gemini/antigravity/brain/aa5fd7cb-e0b1-455c-b599-727da5438575/scratch"
EXPECTED_SHA="3fc48792e8f667333a6397fd9ce6961a5a76cd69160c5af6af074a32c0baf3f4"

python3 - "$WEBC_BIN" "$SCRATCH_FALLBACK/python313.wasm" "$FIX_DIR/python313_unmodified.wasm" "$EXPECTED_SHA" <<'PY'
import hashlib, pathlib, sys

webc_path = pathlib.Path(sys.argv[1])
fallback_path = pathlib.Path(sys.argv[2])
out_path = pathlib.Path(sys.argv[3])
expected_sha = sys.argv[4]

if webc_path.is_file():
    blob = webc_path.read_bytes()
    # Locate exact wasm32 binary inside webc003 container (18,086,812 bytes starting with \0asm\x01\x00\x00\x00)
    magic = b"\x00asm\x01\x00\x00\x00"
    pos = 0
    found = None
    while True:
        idx = blob.find(magic, pos)
        if idx < 0:
            break
        cand = blob[idx : idx + 18086812]
        if hashlib.sha256(cand).hexdigest() == expected_sha:
            found = cand
            break
        pos = idx + 8
    if found is None:
        raise RuntimeError("Could not locate expected unmodified python313.wasm atom inside .webc")
    out_path.write_bytes(found)
elif fallback_path.is_file():
    data = fallback_path.read_bytes()
    assert hashlib.sha256(data).hexdigest() == expected_sha, "Fallback wasm SHA-256 mismatch!"
    out_path.write_bytes(data)
else:
    raise FileNotFoundError("Neither upstream .webc cache nor fallback python313.wasm found")

actual = hashlib.sha256(out_path.read_bytes()).hexdigest()
assert actual == expected_sha, f"SHA mismatch: {actual} != {expected_sha}"
pathlib.Path(str(out_path) + ".sha256").write_text(f"{actual}  {out_path.name}\n")
print(f"[fixtures] Verified 100% unmodified upstream python313.wasm ({out_path.stat().st_size} bytes, sha256={actual})")
PY

if [[ ! -d "$FIX_DIR/python313-rootfs" && -d "$SCRATCH_FALLBACK/python313-rootfs" ]]; then
  rsync -a "$SCRATCH_FALLBACK/python313-rootfs/" "$FIX_DIR/python313-rootfs/"
fi
