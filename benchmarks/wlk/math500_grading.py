"""Measure split grading overhead, without generating answers or ranking models."""

import hashlib
import json
import os
import subprocess
import sys
from pathlib import Path
from time import perf_counter_ns

from live_density import pressure
from measure import ROOT, save, step_summary
from python_world import footprint

sys.path.insert(0, str(ROOT / "benchmarks/leaderboards"))
import math500
from wasix_image import python_image

STEPS = 11


def trial(batch):
    cache = Path(os.environ["UNIFIED_TASK_CACHE"])
    rows = math500.tasks(cache)
    begin, start, previous = perf_counter_ns(), footprint(), pressure()
    times = []
    checksum = hashlib.sha256()
    with python_image("math", os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"]) as execute:
        math500.install(execute, cache)
        setup = perf_counter_ns() - begin
        for cycle in range(STEPS):
            expected = [(i + cycle) % 3 != 0 for i in range(len(rows))]
            pairs = [
                (r["answer"] if take else "", r["answer"]) for take, r in zip(expected, rows, strict=True)
            ]
            t = perf_counter_ns()
            grades = math500.score(execute, pairs, batch)
            times.append(perf_counter_ns() - t)
            if grades != expected:
                raise RuntimeError("reference and blank answers failed")
            checksum.update(bytes(grades))
        live = footprint()
    events = {key: v - previous[key] for key, v in pressure().items()}
    return {
        "start": start,
        "live": live,
        "setup_ns": setup,
        "cold": times[0],
        "warm": times[1:],
        "elapsed_ns": sum(times[1:]),
        "sha256": checksum.hexdigest(),
        "system_page_events": events,
    }


def measure(batch):
    output = subprocess.check_output([sys.executable, "-B", __file__, str(batch)], timeout=600)
    run = json.loads(output)
    return dict(
        step_summary([run]),
        sha256=run["sha256"],
        system_page_events=run["system_page_events"],
        answers_per_second=round(math500.COUNT * (STEPS - 1) * 1e9 / run["elapsed_ns"], 2),
        batch=batch,
    )


if __name__ == "__main__":
    if sys.argv[1:]:
        print(json.dumps(trial(int(sys.argv[1]))))
    else:
        before, after = measure(100), measure(math500.BATCH)
        save(
            "RL-28a",
            __file__,
            before,
            after,
            [
                {
                    "name": "Every ordered verdict matched",
                    "detail": f"All {STEPS * math500.COUNT} answers per mode checked individually, including the cold split. Three rotating masks choose references or blanks.",
                    "passed": before["sha256"] == after["sha256"],
                }
            ],
            "Two sequential fresh Python guest sessions. A step grades 500 answers, including guest invocation, stdin, PRM800K normalization and JSON decoding. First split separate, ten warm splits per process. Batch 100 then 500. No model inference or symbolic fallback timed. Counts measure scoring overhead only. Memory sampled after last grade while the sandbox is still alive. System-wide compression may affect physical and resident bytes.",
            capability="RL-28",
        )
