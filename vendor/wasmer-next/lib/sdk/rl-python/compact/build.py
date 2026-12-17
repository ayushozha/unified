"""Build the import-free guest from the verified PocketPy v2.2.1 source archive."""

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

ARCHIVE_SHA256 = "74e18ee1ac96c3fa830b05a3fd64876d68a73c37920f9b90c0ba87e3bb77b966"
ZIG_VERSION = "0.14.1"


def build(archive, destination):
    with archive.open("rb") as f:
        if hashlib.file_digest(f, "sha256").hexdigest() != ARCHIVE_SHA256:
            raise ValueError("unexpected PocketPy source archive")
        compiler = os.environ.get("ZIG", "zig")
        zig = json.loads(subprocess.check_output([compiler, "env"]))
        if zig["version"] != ZIG_VERSION:
            raise ValueError(f"use Zig {ZIG_VERSION}")
        libc = Path(zig["lib_dir"]) / "libc/wasi/libc-bottom-half"
        guest = Path(__file__).resolve().with_name("guest.c")
        destination = destination.resolve()
        destination.parent.mkdir(parents=True, exist_ok=True)
        f.seek(0)
        with tempfile.TemporaryDirectory(dir=destination.parent) as work:
            with tarfile.open(fileobj=f, mode="r:gz") as src:
                src.extractall(work, filter="data")
            [root] = Path(work).iterdir()
            subprocess.run([sys.executable, "-I", "prebuild.py"], cwd=root, check=True)
            exe = Path(work) / "compact.wasm"
            subprocess.run(
                [
                    compiler,
                    "cc",
                    "-target",
                    "wasm32-wasi",
                    "-std=gnu11",
                    "-O3",
                    "-g0",
                    "-mexec-model=reactor",
                    "-Wl,--strip-all",
                    "-Wl,-z,stack-size=262144",
                    "-Wl,--export-table",
                    "-Wl,--max-memory=33554432",
                    "-DNDEBUG",
                    "-ftrapv",
                    "-DPK_ENABLE_OS=0",
                    "-DPK_ENABLE_DETERMINISM=1",
                    "-DPK_ENABLE_DLL=0",
                    "-DPK_ENABLE_THREADS=0",
                    "-Iinclude",
                    "-I" + str(libc / "cloudlibc/src"),
                    *sorted(p.relative_to(root) for p in (root / "src").rglob("*.c")),
                    libc / "clocks/clock.c",
                    guest,
                    "-o",
                    exe,
                ],
                cwd=root,
                check=True,
            )
            shutil.copyfile(root / "LICENSE", destination.with_suffix(".LICENSE"))
            exe.replace(destination)
    print(hashlib.sha256(destination.read_bytes()).hexdigest(), destination)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    build(args.archive, args.output)
