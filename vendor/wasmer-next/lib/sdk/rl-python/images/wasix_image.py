"""Load checked wheels into a stock CPython WebC. No host mounts or registry."""

import hashlib
import json
from contextlib import contextmanager
from pathlib import Path

from wasmer_rl import WorldConfig
from wheels import assets, verify

PYTHON_SHA256 = "c03ebe0946e66edf598fd7a1f192101f60e4e9c0095aecd04e049989692bdcab"
PYTHON_FILE = "examples/python--python@3.13.5.webc"


def run(guest, source, stdin=b""):
    result = guest.exec("python", "-I", "-B", "-c", source, stdin=stdin)
    if (
        result["code"]
        or result["reason"] != "exited"
        or result["stdout_truncated"]
        or result["stderr_truncated"]
    ):
        detail = result["stderr"][-1024:].decode(errors="replace")
        raise RuntimeError(f"guest {result['reason']} ({result['code']}) {detail}")
    return result["stdout"]


@contextmanager
def python_image(bundle, fixtures, cache, *, timeout_ms=120_000):
    """Yield a runner for trusted guest code and arbitrary binary stdin."""
    package = (Path(fixtures) / PYTHON_FILE).read_bytes()
    if hashlib.sha256(package).hexdigest() != PYTHON_SHA256:
        raise ValueError("unexpected Python WebC digest")
    wheels = assets(bundle)
    payload = bytearray()
    for name, record in wheels.items():
        if Path(name).name != name:
            raise ValueError("invalid wheel name")
        payload.extend(verify(name, record, (Path(cache) / name).read_bytes()))
    manifest = json.dumps(
        {"package_sha256": [PYTHON_SHA256], "commands": ["python"], "stdin": True, "workspace": True}
    )
    config = WorldConfig(timeout_ms=timeout_ms, manifest=manifest)
    with config.sandbox([package]) as guest:
        paths = {"/workspace/" + name: record["size"] for name, record in wheels.items()}
        setup = f"""import sys
for path, size in {paths!r}.items():
    data = sys.stdin.buffer.read(size)
    if len(data) != size:
        raise ValueError('incomplete wheel')
    with open(path, 'xb') as out:
        out.write(data)
"""
        run(guest, setup, bytes(payload))
        del payload
        prefix = f"import sys\nsys.path[:0] = {list(paths)!r}\n"

        def execute(source, stdin=b""):
            return run(guest, prefix + source, stdin)

        yield execute
