"""Prepare pinned pure Python wheels before a run. Guest execution stays offline."""

import argparse
import hashlib
import json
import os
import tempfile
from pathlib import Path
from urllib.request import urlopen


def assets(name):
    if not name.isidentifier():
        raise ValueError("invalid bundle name")
    return json.loads(Path(__file__).with_name(f"{name}.json").read_text())


def verify(name, record, data):
    if len(data) != record["size"] or hashlib.sha256(data).hexdigest() != record["sha256"]:
        raise ValueError(f"size or digest mismatch for {name}")
    return data


def prepare(bundle, cache):
    cache.mkdir(exist_ok=True, parents=True)
    for name, record in assets(bundle).items():
        url = record["url"]
        if (
            Path(name).name != name
            or not name.endswith("-none-any.whl")
            or not url.startswith("https://files.pythonhosted.org/packages/")
            or not url.endswith("/" + name)
        ):
            raise ValueError(f"unexpected wheel source for {name}")
        dest = cache / name
        if dest.exists():
            verify(name, record, dest.read_bytes())
        else:
            with urlopen(url, timeout=30) as response:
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
