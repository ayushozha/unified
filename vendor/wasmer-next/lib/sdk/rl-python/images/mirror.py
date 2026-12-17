"""Pack or install a deterministic offline WASIX cache using the local image pins."""

import argparse
import hashlib
import os
import tarfile
import tempfile
from pathlib import Path, PurePosixPath

from shell_image import BUILT, TOOLS, TOOLS_SHA256, TOOLS_SIZE
from wasix_image import PYTHON_FILE, PYTHON_SHA256, PYTHON_SIZE
from wheels import assets, check_digest

CHUNK = 1024 * 1024
CACHE = "wheels"
FIXTURES = "fixtures"


def inventory(bundles):
    """Only local manifest paths are ever used to read or write members."""
    files = {}

    def add(root, name, spec):
        path = PurePosixPath(name)
        if (
            not name
            or not path.name
            or path.is_absolute()
            or str(path) != name
            or ".." in path.parts
            or "\\" in name
            or ":" in name
            or "\0" in name
            or (root == CACHE and path.name != name)
        ):
            raise ValueError("invalid manifest path")
        record = {"size": spec["size"], "sha256": spec["sha256"]}
        if type(record["size"]) is not int or record["size"] <= 0:
            raise ValueError("invalid pinned size")
        key = f"{root}/{name}"
        if files.setdefault(key, record) != record:
            raise ValueError(f"conflicting pin for {key}")

    for bundle in bundles:
        entries = assets(bundle)
        for name, record in entries.items():
            add(CACHE, name, record)
            for dep in record.get("dependencies", {}).values():
                add(FIXTURES, dep["fixture"], dep)
        if bundle == "shell":
            add(CACHE, TOOLS, {"size": TOOLS_SIZE, "sha256": TOOLS_SHA256})
            for command, spec in BUILT.items():
                add(CACHE, f"{command}.webc", spec)
        elif not any(name.endswith(".webc") for name in entries):
            add(FIXTURES, PYTHON_FILE, {"size": PYTHON_SIZE, "sha256": PYTHON_SHA256})
    if not files:
        raise ValueError("select at least one bundle")
    return dict(sorted(files.items()))


def header(name, record):
    info = tarfile.TarInfo(name)
    info.size = record["size"]
    info.mode = 0o600
    return info.tobuf(format=tarfile.USTAR_FORMAT, encoding="ascii", errors="strict")


def end_blocks(position):
    end = 2 * tarfile.BLOCKSIZE
    return bytes(end + (-(position + end) % tarfile.RECORDSIZE))


def transfer(name, record, source, destination):
    remaining = record["size"]
    digest = hashlib.sha256()
    while remaining:
        block = source.read(min(remaining, CHUNK))
        if not block:
            raise ValueError(f"truncated member {name}")
        digest.update(block)
        if destination is not None:
            destination.write(block)
        remaining -= len(block)
    check_digest(name, record, record["size"] - remaining, digest.hexdigest())


def pack(bundles, cache, fixtures, archive):
    roots = {CACHE: cache, FIXTURES: fixtures}
    with tempfile.NamedTemporaryFile(dir=archive.parent) as output:
        for name, spec in inventory(bundles).items():
            top, relative = name.split("/", 1)
            path = roots[top] / relative
            if (
                not path.is_file()
                or path.resolve() != roots[top].resolve() / relative
                or path.stat().st_size != spec["size"]
            ):
                raise ValueError(f"expected a pinned regular file for {name}")
            output.write(header(name, spec))
            with path.open("rb") as src:
                transfer(name, spec, src, output)
                if src.read(1):
                    raise ValueError(f"oversized member {name}")
            output.write(bytes(-spec["size"] % tarfile.BLOCKSIZE))
        output.write(end_blocks(output.tell()))
        output.flush()
        # Linking a complete file cannot replace an existing path.
        os.link(output.name, archive)


def read_archive(bundles, archive, folder=None):
    with archive.open("rb") as src:
        for name, spec in inventory(bundles).items():
            if src.read(tarfile.BLOCKSIZE) != header(name, spec):
                raise ValueError(f"unexpected header for {name}")
            if folder is None:
                transfer(name, spec, src, None)
            else:
                path = folder / name
                path.parent.mkdir(parents=True, exist_ok=True)
                with path.open("xb") as out:
                    transfer(name, spec, src, out)
            padding = bytes(-spec["size"] % tarfile.BLOCKSIZE)
            if src.read(len(padding)) != padding:
                raise ValueError("invalid tar padding")
        end = end_blocks(src.tell())
        if src.read(len(end) + 1) != end:
            raise ValueError("unexpected end or trailing data")


def install(bundles, archive, target):
    if target.is_symlink() or target.exists():
        raise FileExistsError(target)
    with tempfile.TemporaryDirectory(dir=target.parent) as tmp:
        stage = Path(tmp) / "image"
        stage.mkdir(mode=0o700)
        read_archive(bundles, archive, stage)
        stage.rename(target)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("pack", "verify", "install"))
    parser.add_argument("archive", type=Path)
    parser.add_argument("bundles", nargs="+")
    parser.add_argument("--target", type=Path)
    args = parser.parse_args()
    if (args.mode == "install") != (args.target is not None):
        parser.error("install requires --target, other modes do not accept it")
    if args.mode == "pack":
        pack(
            args.bundles,
            Path(os.environ["WASMER_RL_WHEELS"]),
            Path(os.environ["WASMER_TEST_FILES"]),
            args.archive,
        )
    elif args.mode == "install":
        install(args.bundles, args.archive, args.target)
    else:
        read_archive(args.bundles, args.archive)
