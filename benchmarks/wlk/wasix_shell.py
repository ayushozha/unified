"""Measure the same four offline tools called independently and in a guest pipeline."""

import hashlib
import json
import os
import subprocess
import sys
from time import perf_counter_ns

from measure import ROOT, save, step_summary
from python_world import footprint

IMAGES = ROOT / "vendor/wasmer-next/lib/sdk/rl-python/images"
sys.path.insert(0, str(IMAGES))
from shell_image import shell_image

COUNT = 60
PIPE = """set -o pipefail
rg '^x ' - | sed 's/^x //' | awk '{s+=$1} END {print s}' | jq '. * 2'
"""


def call(guest, *args, stdin):
    data = guest.exec(*args, stdin=stdin)
    if data["code"] or data["reason"] != "exited" or data["stderr"] or data["stdout_truncated"]:
        raise ValueError(data)
    return data["stdout"]


def trial(guest, shell, setup):
    samples = {}
    start = footprint()
    digest = hashlib.sha256()
    times = []
    for i in range(COUNT + 1):
        data = f"x {i}\ny 5\nx 9\n".encode()
        begin = perf_counter_ns()
        if shell:
            data = call(guest, shell, "-ec", PIPE, stdin=data)
        else:
            data = call(guest, "rg", "^x ", "-", stdin=data)
            data = call(guest, "sed", "s/^x //", stdin=data)
            data = call(guest, "awk", "{s+=$1} END {print s}", stdin=data)
            data = call(guest, "jq", ". * 2", stdin=data)
        times.append(perf_counter_ns() - begin)
        if data != f"{(i + 9) * 2}\n".encode():
            raise ValueError("incorrect result")
        digest.update(data)
        if i % 10 == 0:
            samples[str(i + 1)] = footprint()
    row = {
        "start": start,
        "live": footprint(),
        "setup_ns": setup,
        "cold": times[0],
        "warm": times[1:],
        "elapsed_ns": sum(times[1:]),
    }
    return dict(step_summary([row]), sha256=digest.hexdigest(), physical_and_rss_bytes=samples)


def run(mode):
    return json.loads(subprocess.check_output([sys.executable, "-B", __file__, mode], text=True, timeout=240))


if __name__ == "__main__":
    if len(sys.argv) == 2:
        opened = perf_counter_ns()
        mode = sys.argv[1]
        commands = ("dash",) if mode in ("bash", "dash") else ()
        shell = {"direct": None, "pipe": "bash", "bash": "bash", "dash": "dash"}[mode]
        with shell_image(os.environ["WASMER_RL_WHEELS"], commands=commands) as guest:
            print(json.dumps(trial(guest, shell, perf_counter_ns() - opened)))
        raise SystemExit()
    before = run("direct")
    after = run("pipe")
    save(
        "LNG-23a",
        __file__,
        before,
        after,
        [
            {
                "name": "Pipeline parity",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"Each trial checked all {COUNT + 1} outputs against expected numeric results.",
            },
        ],
        "Use a prepared WASMER_RL_WHEELS cache. Run each mode in a fresh process. "
        "Compare four direct WASIX launches with one pipeline invoking the same tools. "
        "Warm measurements exclude the first call. The second path may benefit from compilation caches. "
        "Sample physical memory and RSS every ten actions, starting after the first. Compression is unmeasured.",
        capability="LNG-23",
    )
