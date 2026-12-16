"""An offline command workspace built from digest-pinned WebC packages."""

import hashlib
import json
from pathlib import Path

from wasmer_rl import WorldConfig
from wheels import assets, verify

TOOLS = "shell-tools.webc"
TOOLS_SHA256 = "7a99d49f90eb1b82660a251bf3bd8993970026312e785a22725142aa9a555aff"
COMMANDS = ("bash", "sh", "cat", "pwd", "rg", "sed", "awk", "jq", "patch", "diff", "tar")


def shell_image(cache, *, timeout_ms=30_000, output_bytes=1 << 20):
    """Create a private WASIX workspace for one coding session."""
    records = assets("shell")
    standalone = (Path(cache) / TOOLS).read_bytes()
    if hashlib.sha256(standalone).hexdigest() != TOOLS_SHA256:
        raise ValueError("unexpected tools bundle")
    packages = {}
    hashes = [TOOLS_SHA256]
    for name, record in records.items():
        if "standalone_command" in record:
            continue
        hashes.append(record["sha256"])
        identity = name.removesuffix(".webc").replace("--", "/", 1)
        packages[identity] = verify(name, record, (Path(cache) / name).read_bytes())
    dependencies = {k: v for k, v in packages.items() if k.startswith("wasmer/coreutils@")}
    manifest = json.dumps(
        {
            "package_sha256": hashes,
            "commands": COMMANDS,
            "workspace": True,
            "stdin": True,
        }
    )
    config = WorldConfig(timeout_ms=timeout_ms, output_bytes=output_bytes, manifest=manifest)
    return config.sandbox(
        [standalone] + [v for k, v in packages.items() if k not in dependencies], dependencies=dependencies
    )
