"""Build offline commands from verified source releases using the WASIX C toolchain."""

import argparse
import io
import os
import subprocess
import tarfile
import tempfile
from pathlib import Path
from urllib.request import urlopen

from shell_image import BUILT
from wheels import verify


def extract(root, url, size, sha256):
    name = url.rsplit("/", 1)[-1]
    with urlopen(url, timeout=60) as response:
        data = verify(name, {"size": size, "sha256": sha256}, response.read(size + 1))
    with tarfile.open(fileobj=io.BytesIO(data)) as source:
        source.extractall(root, filter="data")


def build_dash(root, env):
    extract(
        root,
        "https://deb.debian.org/debian/pool/main/d/dash/dash_0.5.13.5.orig.tar.gz",
        261540,
        "40090101a2a491f13e901d3d48e90414f26634628b9bfff35ff540363c227a7d",
    )
    src = root / "dash-0.5.13.5"
    host = subprocess.check_output(["cc", "-dumpmachine"], env=env, text=True).strip()
    build = dict(env, CC_FOR_BUILD="cc", CFLAGS=f"-O2 -ffile-prefix-map={src}=.")
    # Link configure probes without optimizing their deliberately untyped calls.
    # WASIX declares memfd_create but lacks its implementation. Suppress dash's
    # duplicate declaration and use its pipe fallback for here-documents.
    subprocess.run(
        [
            "./configure",
            f"--build={host}",
            "--host=wasm32-unknown-wasi",
            "--disable-dependency-tracking",
            "--disable-memfd-create",
        ],
        cwd=src,
        env=dict(build, WASIXCC_RUN_WASM_OPT="no", ac_cv_func_memfd_create="yes"),
        check=True,
    )
    subprocess.run(["make", "-j1"], cwd=src, env=build, check=True)
    return src / "src/dash", "0.5.13-5", {"dash-COPYING": src / "COPYING"}


BUILDERS = {"dash": build_dash}


def prepare(name, cache, wasmer):
    cache.mkdir(parents=True, exist_ok=True)
    # Disable exception handling for fork and let wasixcc transform the finished module.
    env = {key: os.environ[key] for key in ("HOME", "PATH", "TMPDIR") if key in os.environ}
    env.update(
        CC="wasixcc",
        AR="wasixar",
        RANLIB="wasixranlib",
        WASIXCC_WASM_EXCEPTIONS="no",
        LC_ALL="C",
        SOURCE_DATE_EPOCH="0",
    )
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        binary, version, licenses = BUILDERS[name](root, env)
        project = root / "package"
        project.mkdir()
        (project / f"{name}.wasm").write_bytes(binary.read_bytes())
        (project / "wasmer.toml").write_text(f'''[package]
name = "unified/{name}"
version = "{version}"

[[module]]
name = "{name}"
source = "{name}.wasm"
abi = "wasi"

[[command]]
name = "{name}"
module = "{name}"
runner = "wasi"
''')
        output = root / f"{name}.webc"
        subprocess.run([wasmer, "package", "build", "--quiet", project, "-o", output], check=True, env=env)
        data = verify(output.name, BUILT[name], output.read_bytes())
        with tempfile.TemporaryDirectory(dir=cache) as work:
            for filename, path in licenses.items():
                dest = Path(work) / filename
                dest.write_bytes(path.read_bytes())
                dest.replace(cache / filename)
            dest = Path(work) / output.name
            dest.write_bytes(data)
            dest.replace(cache / output.name)
        print(output.name, BUILT[name]["sha256"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=BUILDERS)
    parser.add_argument("cache", type=Path)
    parser.add_argument("--wasmer", default="wasmer")
    args = parser.parse_args()
    prepare(args.command, args.cache, args.wasmer)
