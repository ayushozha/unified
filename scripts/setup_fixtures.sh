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

# Stage unmodified prebuilt WASIX CPython 3.13 `.so` C/C++/Cython extension wheels (CHK-04 / LNG-17)
WASIX_PKGS_SRC="/Users/ayush/Desktop/01 Wasmer/examples/11-20-2026-sklearn-classifier/python-sklearn-classifier/pkgs"
WHEELS_DIR="$FIX_DIR/wasix-wheels"
if [[ -d "$WASIX_PKGS_SRC" ]]; then
  mkdir -p "$WHEELS_DIR/markupsafe" "$WHEELS_DIR/sklearn/utils" "$WHEELS_DIR/scipy/special" "$WHEELS_DIR/numpy"
  rsync -a --exclude='__pycache__' "$WASIX_PKGS_SRC/numpy/" "$WHEELS_DIR/numpy/"
  cp -f "$WASIX_PKGS_SRC/markupsafe/_speedups.cpython-313-wasm32-wasi.so" "$WHEELS_DIR/markupsafe/"
  cp -f "$WASIX_PKGS_SRC/sklearn/_cyutility.cpython-313-wasm32-wasi.so" "$WHEELS_DIR/sklearn/"
  cp -f "$WASIX_PKGS_SRC/sklearn/utils/_typedefs.cpython-313-wasm32-wasi.so" "$WHEELS_DIR/sklearn/utils/"
  cp -f "$WASIX_PKGS_SRC/sklearn/utils/murmurhash.cpython-313-wasm32-wasi.so" "$WHEELS_DIR/sklearn/utils/"
  cp -f "$WASIX_PKGS_SRC/sklearn/utils/_fast_dict.cpython-313-wasm32-wasi.so" "$WHEELS_DIR/sklearn/utils/"
  cp -f "$WASIX_PKGS_SRC/scipy/_cyutility.cpython-313-wasm32-wasi.so" "$WHEELS_DIR/scipy/"
  cp -f "$WASIX_PKGS_SRC/scipy/special/_comb.cpython-313-wasm32-wasi.so" "$WHEELS_DIR/scipy/special/"
  python3 - "$WHEELS_DIR" <<'PY'
import hashlib, pathlib, sys
wdir = pathlib.Path(sys.argv[1])
expected = {
    "numpy/_core/_multiarray_umath.cpython-313-wasm32-wasi.so": "d706cc1d1b0d9e5e034e8e8b594f20560b0bb97542e09e56765294f29f8b4940",
    "numpy/linalg/_umath_linalg.cpython-313-wasm32-wasi.so": "77f50e1df1dbb5c2936684d002a59b11fde6c2f781e94a7b83e1dd1f52180144",
    "numpy/linalg/lapack_lite.cpython-313-wasm32-wasi.so": "78c9c14e662f694fda40b1f02dffd2e47b9b0876e2302427becce77ae94c2c0b",
    "markupsafe/_speedups.cpython-313-wasm32-wasi.so": "ebe698277be9fbfd316f46a3f65d784b01054d2b08ae0008e00a22d12e87bc0b",
    "sklearn/_cyutility.cpython-313-wasm32-wasi.so": "b67cfa5396a340247ef35bb1c3798f958a5d034854db488f3befabee9e0f1ba5",
    "sklearn/utils/_typedefs.cpython-313-wasm32-wasi.so": "fc34bfde2c6d5affebf39541d72562c175e9e694ccdc93958d3575cb29450c68",
    "sklearn/utils/murmurhash.cpython-313-wasm32-wasi.so": "bd04003033dbb3cef5c193c138bbaad10941013ccd64c847d0460c6edb6a5b2a",
    "sklearn/utils/_fast_dict.cpython-313-wasm32-wasi.so": "f9c72857ecefae0e0e63fdd0057dcf585165d3941bddf30dae905f4d360372b4",
    "scipy/_cyutility.cpython-313-wasm32-wasi.so": "1ef627e7decdfe400349147d0b5469b1bc8e8450150d4776ec43cf412dd7193c",
    "scipy/special/_comb.cpython-313-wasm32-wasi.so": "e2956fe22c5f70ad58082dc645718e32cbf00fc00399f66d20f0f8c2cd7813ec",
}
for rel, exp_sha in expected.items():
    p = wdir / rel
    h = hashlib.sha256(p.read_bytes()).hexdigest()
    assert h == exp_sha, f"SHA-256 mismatch for {rel}: {h} != {exp_sha}"
print(f"[fixtures] Verified {len(expected)} unmodified WASIX .cpython-313-wasm32-wasi.so extension wheels (NumPy 2.5.1 + scikit-learn 1.8.0 + SciPy 1.18.0 + MarkupSafe 3.0.3)")
PY
fi
