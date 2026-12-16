"""Run each native OmniWorld measurement in its own process, sequentially."""

import json
import os
import subprocess

from measure import ROOT, step_summary

ENGINE = ROOT / "benchmarks/omniworld/engine"


def measure(test, mode, count, expected=None):
    row, digest = trial(test, mode, count, expected)
    return dict(step_summary([row]), sha256=digest)


def trial(test, mode, count, expected=None):
    result = subprocess.run(
        [
            "cargo",
            "+nightly",
            "test",
            "--locked",
            "--release",
            "--bin",
            "wasmer8-omniworld",
            "--",
            "--exact",
            test,
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ],
        check=False,
        cwd=ENGINE,
        env={**os.environ, "UNIFIED_MODE": mode},
        capture_output=True,
        text=True,
        timeout=1800,
    )
    if result.returncode or result.stdout.count("OMNI_RESULT ") != 1 or "1 passed;" not in result.stdout:
        raise RuntimeError(result.stderr[-2000:] + result.stdout[-1500:])
    start, live, setup, samples, digest = json.loads(
        result.stdout.split("OMNI_RESULT ", 1)[1].splitlines()[0]
    )
    if (
        min(*start, *live, setup, *samples) <= 0
        or len(samples) != count
        or (expected is not None and digest != expected)
    ):
        raise ValueError("invalid measurements or incorrect results")
    row = {
        "start": start,
        "live": live,
        "setup_ns": setup,
        "cold": samples[0],
        "warm": samples[1:],
        "elapsed_ns": sum(samples[1:]),
    }
    return row, digest
