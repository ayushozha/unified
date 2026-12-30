"""Build a static Linux worker and stage the trusted, offline ChronoLab inputs."""

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ENGINE = HERE.parent / "engine"
BINARY = "wasmer8-omniworld"
MACHINES = {"x86_64-unknown-linux-gnu": 62, "aarch64-unknown-linux-gnu": 183}
MODULE = "python313_unmodified.wasm"
DIRECTORIES = ("python313-rootfs", "chronolab-wheels", "testing-wheels")


def verify_binary(exe, target):
    with exe.open("rb") as f:
        head = f.read(20)
    if (
        len(head) != 20
        or head[:6] != b"\x7fELF\x02\x01"
        or int.from_bytes(head[16:18], "little") not in (2, 3)
        or int.from_bytes(head[18:20], "little") != MACHINES[target]
    ):
        raise ValueError(f"expected a 64-bit Linux executable for {target}")
    reader = shutil.which("llvm-readelf") or shutil.which("readelf")
    if not reader:
        raise RuntimeError("install llvm-readelf or readelf")
    info = subprocess.check_output(
        [reader, "-W", "-l", "-d", exe], env={**os.environ, "LC_ALL": "C"}, text=True
    )
    if "LOAD" not in info or "INTERP" in info or "NEEDED" in info:
        raise ValueError("expected a statically linked program without a loader or shared libraries")


def build(target, issuer=None, deployment=None):
    if (issuer is None) != (deployment is None):
        raise ValueError("supply both the issuer public key and the deployment name")
    env = os.environ.copy()
    for key in ("UNIFIED_BYOC_ISSUER", "UNIFIED_BYOC_DEPLOYMENT"):
        env.pop(key, None)
    features = []
    if issuer is not None:
        from issue_license import check_deployment, issuer_key

        env["UNIFIED_BYOC_DEPLOYMENT"] = check_deployment(deployment)
        env["UNIFIED_BYOC_ISSUER"] = issuer_key(issuer)
        features = ["--features", "byoc"]
    output = subprocess.run(
        [
            "cargo",
            "+nightly",
            "rustc",
            "--locked",
            *features,
            "--release",
            "--target",
            target,
            "--bin",
            BINARY,
            "--message-format=json-render-diagnostics",
            "--",
            "-C",
            "target-feature=+crt-static",
        ],
        cwd=ENGINE,
        env=env,
        check=True,
        text=True,
        stdout=subprocess.PIPE,
    )
    [exe] = [
        row["executable"]
        for line in output.stdout.splitlines()
        if (row := json.loads(line)).get("executable") and row["target"]["name"] == BINARY
    ]
    return Path(exe)


def copy_tree(source, destination):
    # Input roots can point to the verified package mount. No links inside it.
    source = source.resolve(strict=True)
    if not source.is_dir():
        raise NotADirectoryError(source)
    destination.mkdir()
    for path in source.rglob("*"):
        if path.is_symlink() or path.suffix == ".wasmu" or not (path.is_file() or path.is_dir()):
            raise ValueError(f"unexpected fixture entry {path}")
        out = destination / path.relative_to(source)
        if path.is_dir():
            out.mkdir(exist_ok=True)
        else:
            out.parent.mkdir(exist_ok=True, parents=True)
            shutil.copyfile(path, out)


def package(target, exe, fixtures, out):
    verify_binary(exe, target)
    if out.is_symlink() or out.exists():
        raise FileExistsError(out)
    for folder in DIRECTORIES:
        if out.resolve().is_relative_to((fixtures / folder).resolve()):
            raise ValueError("output inside input")
    with tempfile.TemporaryDirectory(dir=out.parent) as temp:
        stage = Path(temp) / "bundle"
        inputs = stage / "fixtures"
        inputs.mkdir(parents=True)
        shutil.copyfile(fixtures / MODULE, inputs / MODULE)
        for name in DIRECTORIES:
            copy_tree(fixtures / name, inputs / name)
        for path in (exe, HERE / "slurm.sh", HERE / "Apptainer.def"):
            dest = stage / (BINARY if path == exe else path.name)
            shutil.copyfile(path, dest)
            dest.chmod(0o755 if path == exe or path.suffix == ".sh" else 0o644)
        # The manifest detects transfer errors. The submitting user must trust the original bundle.
        entries = {}
        for path in sorted(stage.rglob("*")):
            if path.is_file():
                with path.open("rb") as f:
                    entries[path.relative_to(stage).as_posix()] = hashlib.file_digest(f, "sha256").hexdigest()
        (stage / "manifest.json").write_text(
            json.dumps({"target": target, "sha256": entries}, indent=2) + "\n"
        )
        stage.rename(out)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", choices=MACHINES)
    parser.add_argument("destination", type=Path)
    parser.add_argument("--issuer", type=Path, help="Ed25519 public key for an offline licensed worker")
    parser.add_argument("--deployment", help="deployment name to bind into the licensed worker")
    args = parser.parse_args()
    package(
        args.target,
        build(args.target, args.issuer, args.deployment),
        Path(os.environ["UNIFIED_OMNI_FIXTURES"]),
        args.destination,
    )
