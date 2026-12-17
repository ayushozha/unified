"""Load checked wheels into a stock CPython WebC. No host mounts or registry."""

import hashlib
import json
from contextlib import contextmanager
from pathlib import Path

from wheels import NATIVE_SUFFIX, assets, verify

PYTHON_SIZE = 44_680_028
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


def installer(paths, site):
    # CPython cannot load WebAssembly extension modules via zipimport. Unpack
    # inside this guest only, from the same bytes verified above.
    return f"""import sys
site = {site!r}
if site:
    import io, zipfile
    from pathlib import PurePosixPath

for path, size in {paths!r}.items():
    data = sys.stdin.buffer.read(size)
    if len(data) != size:
        raise ValueError('incomplete wheel')
    if site:
        with zipfile.ZipFile(io.BytesIO(data)) as archive:
            for item in archive.namelist():
                member = PurePosixPath(item)
                if member.is_absolute() or '..' in member.parts:
                    raise ValueError('unsafe wheel member')
            archive.extractall(site)
    else:
        with open(path, 'xb') as out:
            out.write(data)
"""


@contextmanager
def python_image(bundle, fixtures, cache, *, timeout_ms=120_000, loopback=False):
    """Yield a runner for trusted guest code and arbitrary binary stdin."""
    with _session(bundle, fixtures, cache, timeout_ms, tools=False, loopback=loopback) as (_, execute):
        yield execute


def agent_image(fixtures, cache, *, timeout_ms=120_000):
    """Open a shared private workspace and yield the command and Python runners."""
    return _session("web", fixtures, cache, timeout_ms, tools=True)


@contextmanager
def _session(bundle, fixtures, cache, timeout_ms, *, tools, loopback=False):
    from wasmer_rl import WorldConfig

    if not isinstance(loopback, bool):
        raise TypeError("loopback must be a boolean")
    wheels = assets(bundle)
    runtimes = [name for name in wheels if name.endswith(".webc")]
    dependencies = {}
    digests = []
    if runtimes:
        [name] = runtimes
        runtime = wheels.pop(name)
        package = verify(name, runtime, (Path(cache) / name).read_bytes())
        digests.append(runtime["sha256"])
        for key, spec in runtime["dependencies"].items():
            content = (Path(fixtures) / spec["fixture"]).read_bytes()
            dependencies[key] = verify(key, spec, content)
            digests.append(spec["sha256"])
    else:
        package = (Path(fixtures) / PYTHON_FILE).read_bytes()
        if hashlib.sha256(package).hexdigest() != PYTHON_SHA256:
            raise ValueError("unexpected Python WebC digest")
        digests.append(PYTHON_SHA256)
    payload = bytearray()
    for name, record in wheels.items():
        if Path(name).name != name:
            raise ValueError("invalid wheel name")
        payload.extend(verify(name, record, (Path(cache) / name).read_bytes()))
    archives, commands = [package], ["python"]
    if tools:
        from shell_image import shell_packages

        packages, deps, hashes, allowed = shell_packages(cache, ("dash",))
        for key, data in deps.items():
            if dependencies.setdefault(key, data) != data:
                raise ValueError(f"conflicting dependency {key}")
        archives.extend(packages)
        commands.extend(allowed)
        digests.extend(hashes)
    grants = {"package_sha256": digests, "commands": commands, "stdin": True, "workspace": True}
    if loopback:
        grants["network"] = "loopback"
    manifest = json.dumps(grants)
    config = WorldConfig(timeout_ms=timeout_ms, manifest=manifest)
    with config.sandbox(archives, dependencies=dependencies) as guest:
        paths = {"/workspace/" + name: record["size"] for name, record in wheels.items()}
        site = "/workspace/site-packages" if any(name.endswith(NATIVE_SUFFIX) for name in wheels) else None
        setup = installer(paths, site)
        run(guest, setup, bytes(payload))
        del payload
        search = [site] if site else list(paths)
        prefix = f"import sys\nsys.path[:0] = {search!r}\n"

        def execute(source, stdin=b""):
            return run(guest, prefix + source, stdin)

        yield guest, execute
