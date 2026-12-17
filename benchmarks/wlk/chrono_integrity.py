"""Check ordinary service commands against the immediately preceding worker."""

import hashlib
import json
import os
import sys
from time import perf_counter_ns

from live_density import pressure
from measure import ROOT, save, step_summary

sys.path.insert(0, str(ROOT / "benchmarks/omniworld"))
from chronolab_scenarios import scenario
from chronolab_worker import IncidentWorker

COMMANDS = (
    "<python>reconcile()</python>",
    "<python>settle()</python>",
    "<sql>SELECT COUNT(*) FROM orders</sql>",
    "<submit/>",
)
EPISODES = 32


def trial(path):
    digest = hashlib.sha256()
    times = []
    events = pressure()
    begin = perf_counter_ns()
    with IncidentWorker(path) as worker:
        start = worker.stats()["memory"]
        case = scenario("train", 0)
        worker.open(case)
        worker.save(0)
        setup = perf_counter_ns() - begin
        for i in range(EPISODES):
            worker.restore(0)
            for command in COMMANDS:
                t = perf_counter_ns()
                reply = worker.turn(command)
                times.append(perf_counter_ns() - t)
                if not reply["ok"]:
                    raise ValueError("unexpected refusal")
                digest.update(json.dumps(reply, sort_keys=True).encode())
            if not reply["done"]:
                raise RuntimeError("unfinished case")
            if i in (0, EPISODES - 1):
                grade = worker.grade()
                if grade["reward"] != 2 or grade.get("integrity"):
                    raise RuntimeError("normal episode lost credit")
                digest.update(json.dumps(grade, sort_keys=True).encode())
        worker.release(0)
        end = worker.stats()
        if end["turns"] != len(times) or end["saved"] != 0:
            raise RuntimeError("turn count or slot leak")
    return {
        "start": start,
        "live": end["memory"],
        "setup_ns": setup,
        "cold": times[0],
        "warm": times[1:],
        "elapsed_ns": sum(times[1:]),
        "sha256": digest.hexdigest(),
        "system_page_events": {k: v - events[k] for k, v in pressure().items()},
    }


def summary(rows):
    return dict(
        step_summary(rows),
        sha256=sorted({r["sha256"] for r in rows}),
        system_page_events=[r["system_page_events"] for r in rows],
    )


if __name__ == "__main__":
    prior = os.environ["UNIFIED_INCIDENT_BASE"]
    current = os.environ["UNIFIED_INCIDENT_WORKER"]
    if os.path.samefile(prior, current):
        raise ValueError("provide two separately built executables")
    baseline, protected = [], []
    for path in (prior, current, current, prior):
        (baseline if path == prior else protected).append(trial(path))
    before, after = summary(baseline), summary(protected)
    save(
        "RL-25a",
        __file__,
        before,
        after,
        [
            {
                "name": "Clean worker behavior",
                "passed": len(before["sha256"]) == 1 and before["sha256"] == after["sha256"],
                "detail": f"Four workers each process {EPISODES * len(COMMANDS)} commands. All public results and both private terminal grades per worker must match. No outstanding slot after release.",
            }
        ],
        "Before and after executables run sequentially in both orders. Each local pipe call includes request encoding, the actual guest action, a market step and reply parsing. Restore the same starting snapshot before each episode. Boot, restore, private grading and result hashing are untimed. Physical and resident bytes are the worker's own at startup and after slot release. Machine-wide compression can affect both. No model training.",
        capability="RL-25",
    )
