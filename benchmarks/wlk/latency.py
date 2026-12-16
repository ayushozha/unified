"""Use the same HDR implementation as the Rust runners, after timing stops."""

import functools
import json
import subprocess
from pathlib import Path

MANIFEST = Path(__file__).resolve().parents[1] / "latency" / "Cargo.toml"


@functools.lru_cache(maxsize=1)
def binary():
    result = subprocess.run(
        [
            "cargo",
            "+nightly",
            "build",
            "--release",
            "--locked",
            "--manifest-path",
            str(MANIFEST),
            "--message-format=json-render-diagnostics",
        ],
        check=True,
        stdout=subprocess.PIPE,
        text=True,
        timeout=300,
    )
    for line in result.stdout.splitlines():
        entry = json.loads(line)
        if entry.get("executable") and entry["target"]["name"] == "benchmark-latency":
            return entry["executable"]
    raise RuntimeError("missing benchmark-latency executable")


def hdr_ns(samples):
    """Return the histogram in ns. Never reconstruct samples from summary percentiles."""
    values = list(samples)
    if not values or any(type(x) is not int or not 0 <= x < 2**64 for x in values):
        raise ValueError("expected nonempty unsigned nanosecond samples")
    result = subprocess.run(
        [binary()], input=json.dumps(values), stdout=subprocess.PIPE, check=True, text=True, timeout=60
    )
    summary = json.loads(result.stdout)
    if summary["n"] != len(values) or summary["unit"] != "ns":
        raise ValueError("incorrect histogram count or unit")
    return summary
