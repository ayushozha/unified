"""Compare submitting the same trusted incident through pipes and a mounted JSON file."""

import hashlib
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path
from time import perf_counter_ns

from live_density import pressure
from measure import ROOT, distribution, save

sys.path.insert(0, str(ROOT / "benchmarks/omniworld"))
from chrono_integrity import COMMANDS
from chronolab_scenarios import scenario
from chronolab_sources import sources


def requests():
    case = scenario("train", 0)
    operations = [
        ("stats", None),
        ("open", {"settings": case.settings(), "files": sources(case)}),
        *(("turn", command) for command in COMMANDS),
        ("grade", None),
        ("stats", None),
    ]
    return b"".join(json.dumps(item, separators=(",", ":")).encode() + b"\n" for item in operations)


def check(output):
    rows = [json.loads(line) for line in output.splitlines()]
    if len(rows) != len(COMMANDS) + 5 or not rows[0]["ready"]:
        raise ValueError("incomplete worker output")
    first, opened, *turns, grade, last = [r["result"] for r in rows[1:]]
    if (
        first["turns"]
        or last["turns"] != len(COMMANDS)
        or last["saved"]
        or not all(t["ok"] for t in turns)
        or not turns[-1]["done"]
        or grade["reward"] != 2
        or min(*first["memory"], *last["memory"]) <= 0
    ):
        raise ValueError("incorrect work or private score")
    sha = hashlib.sha256(json.dumps([opened, turns, grade], sort_keys=True).encode()).hexdigest()
    return {
        "sha256": sha,
        "initial_bytes": first["memory"],
        "live_bytes": last["memory"],
        "counters": last["memory_counters"],
    }


def trial(folder, file):
    contents = requests()
    env = {k: os.environ[k] for k in ("UNIFIED_OMNI_FIXTURES", "RAYON_NUM_THREADS") if k in os.environ}
    if file:
        path = folder / "requests.jsonl"
        path.write_bytes(contents)
        env["UNIFIED_INCIDENT_INPUT"] = str(path)
    pages = pressure()
    start = perf_counter_ns()
    process = subprocess.run(
        [os.environ["UNIFIED_INCIDENT_WORKER"], "--chronolab"],
        input=b"" if file else contents,
        stdout=subprocess.PIPE,
        check=True,
        timeout=300,
        env=env,
    )
    duration = perf_counter_ns() - start
    return dict(
        check(process.stdout),
        elapsed_ns=duration,
        page_events={k: v - pages[k] for k, v in pressure().items()},
    )


def summary(rows):
    return {"job_ns": distribution(r["elapsed_ns"] for r in rows), "runs": rows}


if __name__ == "__main__":
    if sys.argv[1:] == ["--requests"]:
        sys.stdout.buffer.write(requests())
    elif sys.argv[1:] == ["--check"]:
        print(json.dumps(check(sys.stdin.buffer.read())))
    else:
        pipe, file = [], []
        with tempfile.TemporaryDirectory() as tmp:
            for via_file in (False, True, True, False):
                (file if via_file else pipe).append(trial(Path(tmp), via_file))
        save(
            "INF-01",
            __file__,
            summary(pipe),
            summary(file),
            [
                {
                    "name": "Ordered results",
                    "passed": len({r["sha256"] for r in pipe + file}) == 1,
                    "detail": "All four workers executed one case with four accepted turns, a full private score and zero saved handles.",
                }
            ],
            "Four fresh macOS ARM64 worker processes start from the same prewarmed compiled cache. Timing begins before launch and includes all responses, grading and shutdown. File staging, result verification, pod admission, scheduling and image download excluded. Memory in bytes at the first and final stats request. Two samples per mode. Cluster testing is separate.",
        )
