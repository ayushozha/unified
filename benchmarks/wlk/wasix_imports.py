"""Measure mixed import/fixup lookup against the previous scan on macOS."""

import ctypes
import hashlib
import json
import os
import subprocess

from measure import ROOT, save, step_summary

TEST = "runtime::graph::tests::measure_function_imports"
EXPECTED = [2 * i + 2 if i < 1024 else 0 for i in range(2048)]


def executable():
    proc = subprocess.run(
        [
            "cargo",
            "+nightly",
            "test",
            "--locked",
            "--config",
            "profile.test.package.wasix-dylink.opt-level=3",
            "-p",
            "wasix-dylink",
            "--lib",
            "--no-run",
            "--message-format=json",
        ],
        cwd=ROOT / "vendor/wasmer-next",
        check=True,
        text=True,
        stdout=subprocess.PIPE,
        timeout=900,
    )
    outputs = (json.loads(line) for line in proc.stdout.splitlines())
    [binary] = [
        obj["executable"]
        for obj in outputs
        if obj.get("executable") and obj["target"]["name"] == "wasix_dylink"
    ]
    return binary


def memory(pid):
    counters = (ctypes.c_uint64 * 64)()
    if ctypes.CDLL(None).proc_pid_rusage(pid, 2, ctypes.byref(counters)):
        raise OSError("proc_pid_rusage failed")
    return [counters[9], counters[8]]


def run(binary, mode):
    env = {**os.environ, "UNIFIED_LOOKUP": mode}
    with subprocess.Popen(
        [binary, "--exact", TEST, "--ignored", "--nocapture", "--test-threads=1"],
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
    ) as proc:
        try:
            start = memory(proc.pid)
            for line in proc.stdout:
                if "LOOKUP " in line:
                    setup, samples, results = json.loads(line.split("LOOKUP ", 1)[1])
                    live = memory(proc.pid)
                    break
            else:
                raise ValueError("measurement missing")
            proc.communicate("\n", timeout=10)
            if proc.returncode or len(samples) != 33 or min(samples) <= 0 or results != EXPECTED:
                raise ValueError("invalid measurement or lookup result")
        finally:
            if proc.poll() is None:
                proc.kill()
    return {
        "start": start,
        "live": live,
        "setup_ns": setup,
        "cold": samples[0],
        "warm": samples[1:],
        "elapsed_ns": sum(samples[1:]),
        "sha256": hashlib.sha256(json.dumps(results).encode()).hexdigest(),
    }


if __name__ == "__main__":
    binary = executable()
    trials = {"scan": [], "indexed": []}
    for reverse in range(4):
        for mode in reversed(trials) if reverse % 2 else trials:
            trials[mode].append(run(binary, mode))
    before, after = [
        dict(step_summary(rows), sha256=sorted({r["sha256"] for r in rows})) for rows in trials.values()
    ]
    save(
        "LNG-03a",
        __file__,
        before,
        after,
        [
            {
                "name": "Mixed imports",
                "passed": before["sha256"] == after["sha256"] and len(after["sha256"]) == 1,
                "detail": "Each of 264 sweeps checked all 2,048 ordinals, including 1,024 local definitions.",
            }
        ],
        "One step is one full lookup sweep over mixed function and global imports and local definitions. "
        "Four process pairs alternate order. The test crate is optimized at level 3. Both paths retain "
        "the index, so memory totals describe the same library layout. Sample live Darwin physical footprint "
        "and RSS after the sweeps. Compression and peak memory are unmeasured. "
        "This measures just import lookup, excluding compilation, alias chasing and guest execution.",
        capability="LNG-03",
    )
