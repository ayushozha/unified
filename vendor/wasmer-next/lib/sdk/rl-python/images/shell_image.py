"""An offline command workspace built from digest-pinned WebC packages."""

import hashlib
import json
from pathlib import Path

from wheels import assets, verify

TOOLS = "shell-tools.webc"
TOOLS_SIZE = 3_265_071
TOOLS_SHA256 = "7a99d49f90eb1b82660a251bf3bd8993970026312e785a22725142aa9a555aff"
BUILT = {
    "git": {
        "size": 7014492,
        "sha256": "cdf1d80f4b0fba2bb7fd537b3649de9875abfcda41e8f944ca828bca633fb000",
    },
    "dash": {
        "size": 388644,
        "sha256": "e7b515fd7184c4f7f5ffa69e30893b8b924ac1a53d556488879be03399a88cb3",
    },
}
COMMANDS = ("bash", "sh", "cat", "pwd", "rg", "sed", "awk", "jq", "patch", "diff", "tar")


def shell_packages(cache, commands):
    """Verify all local archives before adding any to a sandbox."""
    selected = tuple(commands)
    if len(set(selected)) != len(selected) or not set(selected) <= BUILT.keys():
        raise ValueError("expected distinct, supported extra commands")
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
    archives = [standalone] + [v for k, v in packages.items() if k not in dependencies]
    for command in selected:
        filename = f"{command}.webc"
        record = BUILT[command]
        archives.append(verify(filename, record, (Path(cache) / filename).read_bytes()))
        hashes.append(record["sha256"])
    return archives, dependencies, hashes, COMMANDS + selected


def shell_image(cache, *, commands=(), timeout_ms=30_000, output_bytes=1 << 20):
    """Create a private WASIX workspace for one coding session."""
    from wasmer_rl import WorldConfig

    archives, dependencies, hashes, allowed = shell_packages(cache, commands)
    manifest = json.dumps(
        {
            "package_sha256": hashes,
            "commands": allowed,
            "workspace": True,
            "stdin": True,
        }
    )
    config = WorldConfig(timeout_ms=timeout_ms, output_bytes=output_bytes, manifest=manifest)
    return config.sandbox(archives, dependencies=dependencies)
