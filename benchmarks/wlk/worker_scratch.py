"""Compare a prewarmed local cache with fresh private compilation and identical incident turns."""

import hashlib
import json
import os
import sys
import tempfile
from pathlib import Path
from time import perf_counter_ns

from live_density import pressure
from measure import ROOT, save, step_summary

sys.path.insert(0, str(ROOT / "benchmarks/omniworld"))
from chrono_integrity import COMMANDS
from chronolab_scenarios import scenario
from chronolab_worker import IncidentWorker

KEY = "UNIFIED_OMNI_SCRATCH"
REPEATS = 8


def trial(scratch):
    previous = os.environ.pop(KEY, None)
    if scratch is not None:
        os.environ[KEY] = str(scratch)
    events = pressure()
    digest = hashlib.sha256()
    samples = []
    try:
        t = perf_counter_ns()
        with IncidentWorker(timeout=300) as worker:
            setup = perf_counter_ns() - t
            start = worker.stats()["memory"]
            worker.open(scenario("train", 0))
            worker.save(0)
            for i in range(REPEATS):
                worker.restore(0)
                for action in COMMANDS:
                    t = perf_counter_ns()
                    reply = worker.turn(action)
                    samples.append(perf_counter_ns() - t)
                    if not reply["ok"]:
                        raise ValueError("command was refused")
                    digest.update(json.dumps(reply, sort_keys=True).encode())
                if not reply["done"]:
                    raise ValueError("unfinished incident")
                if i in (0, REPEATS - 1):
                    grade = worker.grade()
                    if grade["reward"] != 2:
                        raise ValueError("changed final grade")
                    digest.update(json.dumps(grade, sort_keys=True).encode())
            worker.release(0)
            status = worker.stats()
            if status["saved"] or status["turns"] != len(samples):
                raise ValueError("missing turns or retained handles")
            size = 0
            if scratch is not None:
                [work] = scratch.iterdir()
                size = sum(p.stat().st_size for p in work.rglob("*") if p.is_file())
                if size == 0:
                    raise ValueError("worker produced no private artifacts")
    finally:
        os.environ.pop(KEY, None)
        if previous is not None:
            os.environ[KEY] = previous
    if worker.child.returncode != 0 or (scratch is not None and list(scratch.iterdir())):
        raise ValueError("unclean worker exit")
    return {
        "start": start,
        "live": status["memory"],
        "setup_ns": setup,
        "cold": samples[0],
        "warm": samples[1:],
        "elapsed_ns": sum(samples[1:]),
        "scratch_bytes": size,
        "sha256": digest.hexdigest(),
        "system_page_events": {k: v - events[k] for k, v in pressure().items()},
    }


def summary(rows):
    return dict(
        step_summary(rows),
        sha256=sorted({r["sha256"] for r in rows}),
        scratch_bytes=[r["scratch_bytes"] for r in rows],
        system_page_events=[r["system_page_events"] for r in rows],
    )


if __name__ == "__main__":
    shared, private = [], []
    with tempfile.TemporaryDirectory() as folder:
        for use in (False, True, True, False):
            row = trial(Path(folder) if use else None)
            (private if use else shared).append(row)
            print(use, row["setup_ns"], row["scratch_bytes"], flush=True)
    before, after = summary(shared), summary(private)
    save(
        "INF-02a",
        __file__,
        before,
        after,
        [
            {
                "name": "Guest outcome and grade",
                "passed": len(before["sha256"]) == 1 and before["sha256"] == after["sha256"],
                "detail": "All four workers matched on every response and both private grades. Each finished without retained handles.",
            },
            {
                "name": "Fresh private compilation",
                "passed": all(r["scratch_bytes"] > 0 for r in private),
                "detail": "Each private worker wrote its own artifacts and removed them at EOF.",
            },
        ],
        "Four macOS ARM64 releases, warmed original cache, fresh private scratch twice, original cache. Time process launch through ready. Time 32 accepted commands per worker, excluding restores and grading. Record worker physical and resident bytes. System counters include other processes. Linux ELF and Slurm launcher checks are separate. No hosted scheduler performance is inferred.",
        capability="INF-02",
    )
