"""Prepare pinned WASIX Python packages before a run. Guest execution stays offline."""

import argparse
import hashlib
import json
import os
import tempfile
from pathlib import Path
from urllib.parse import quote
from urllib.request import Request, urlopen

NATIVE_SUFFIX = "-cp313-cp313-wasix_wasm32.whl"


def manifest(name):
    if not name.isidentifier():
        raise ValueError("invalid bundle name")
    return json.loads(Path(__file__).with_name(f"{name}.json").read_text())


def assets(name):
    files, seen, packages = {}, set(), set()
    while name is not None:
        if name in seen:
            raise ValueError(f"cyclic bundle reference to {name}")
        seen.add(name)
        layer = manifest(name)
        name = layer.pop("runtime", None)
        for filename, spec in layer.items():
            package = filename.split("-", 1)[0].lower() if filename.endswith(".whl") else filename
            if package in packages:
                raise ValueError(f"duplicate package {package}")
            packages.add(package)
            files[filename] = spec
    return files


def check_digest(name, record, size, digest):
    if size != record["size"] or digest != record["sha256"]:
        raise ValueError(f"size or digest mismatch for {name}")


def verify(name, record, data):
    check_digest(name, record, len(data), hashlib.sha256(data).hexdigest())
    return data


def wheel_source(name, url):
    pure = name.endswith("-none-any.whl")
    if pure and url.startswith("https://files.pythonhosted.org/packages/") and url.endswith("/" + name):
        return True
    project = name.split("-", 1)[0].lower().replace("_", "-")
    expected = f"https://python-registry.wasmer.app/simple/{project}/{quote(name, safe='')}"
    return (pure or name.endswith(NATIVE_SUFFIX)) and url == expected


def prepare(bundle, cache):
    cache.mkdir(exist_ok=True, parents=True)
    for name, record in assets(bundle).items():
        url = record["url"]
        wheel = wheel_source(name, url)
        webc = name.endswith(".webc") and url == f"https://cdn.wasmer.io/webcimages/{record['sha256']}.webc"
        if Path(name).name != name or not (wheel or webc):
            raise ValueError(f"unexpected source for {name}")
        dest = cache / name
        if dest.exists():
            verify(name, record, dest.read_bytes())
        else:
            request = Request(
                url,
                headers={
                    "User-Agent": "Unified-WASIX-Images/1.0",
                    "Accept": "application/webc" if webc else "application/octet-stream",
                },
            )
            with urlopen(request, timeout=60) as response:
                data = verify(name, record, response.read(record["size"] + 1))
            with tempfile.NamedTemporaryFile(dir=cache, delete=False) as tmp:
                tmp.write(data)
            try:
                os.replace(tmp.name, dest)
            finally:
                Path(tmp.name).unlink(missing_ok=True)
        print(name, record["sha256"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bundle")
    parser.add_argument("cache", type=Path)
    args = parser.parse_args()
    prepare(args.bundle, args.cache)
