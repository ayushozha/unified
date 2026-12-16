"""Assemble the pinned editing tools without mounting competing /bin volumes."""

import argparse
import hashlib
import subprocess
import tempfile
from pathlib import Path

from shell_image import TOOLS, TOOLS_SHA256
from wheels import assets, prepare, verify


def assemble(cache, wasmer):
    prepare("shell", cache)
    with tempfile.TemporaryDirectory(dir=cache) as work:
        root = Path(work).resolve()
        project = root / "tools"
        project.mkdir()
        manifest = '[package]\nname = "unified/coding-utils"\nversion = "0.1.0"\n'
        for name, record in assets("shell").items():
            command = record.get("standalone_command")
            if not command:
                continue
            if not command.isalnum():
                raise ValueError("invalid standalone command name")
            src = root / name
            src.write_bytes(verify(name, record, (cache / name).read_bytes()))
            out = root / command
            subprocess.run(
                [wasmer, "package", "unpack", "--format", "webc", "--quiet", "-o", out, src],
                check=True,
            )
            # Keep the portable executable unchanged, without its package's /bin mount.
            (project / f"{command}.wasm").write_bytes((out / command).read_bytes())
            manifest += f'''
[[module]]
name = "{command}"
source = "{command}.wasm"
abi = "wasi"

[[command]]
name = "{command}"
module = "{command}"
runner = "wasi"
'''
        (project / "wasmer.toml").write_text(manifest)
        bundle = root / TOOLS
        subprocess.run([wasmer, "package", "build", project, "--quiet", "-o", bundle], check=True)
        actual = hashlib.sha256(bundle.read_bytes()).hexdigest()
        if actual != TOOLS_SHA256:
            raise ValueError(f"unexpected tools digest {actual}, check the builder version")
        bundle.replace(cache / TOOLS)
        print(TOOLS, actual)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cache", type=Path)
    parser.add_argument("--wasmer", default="wasmer")
    args = parser.parse_args()
    assemble(args.cache, args.wasmer)
