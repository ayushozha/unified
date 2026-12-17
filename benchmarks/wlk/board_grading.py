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

STEPS = 11


def trial(batch, adapter, bundle, select, install, subset):
    from wasix_image import python_image

    cache = Path(os.environ["UNIFIED_TASK_CACHE"])
    rows = adapter.tasks(cache)
    if subset is not None:
        rows = [row for row in rows if subset(row)]
    if not rows:
        raise ValueError("missing cases")
    begin, start, previous = perf_counter_ns(), footprint(), pressure()
    times = []
    checksum = hashlib.sha256()
    with python_image(bundle, os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"]) as execute:
        if install is not None:
            install(execute, cache)
        setup = perf_counter_ns() - begin
        for cycle in range(STEPS):
            expected = [(i + cycle) % 3 != 0 for i in range(len(rows))]
            pairs = [select(r, take) for take, r in zip(expected, rows, strict=True)]
            t = perf_counter_ns()
            grades = adapter.score(execute, pairs, batch)
            times.append(perf_counter_ns() - t)
            if grades != expected:
                raise RuntimeError("reference and blank answers failed")
            checksum.update(bytes(grades))
        live = footprint()
    events = {key: v - previous[key] for key, v in pressure().items()}
    return {
        "cases": len(rows),
        "start": start,
        "live": live,
        "setup_ns": setup,
        "cold": times[0],
        "warm": times[1:],
        "elapsed_ns": sum(times[1:]),
        "sha256": checksum.hexdigest(),
        "system_page_events": events,
    }


def measure(path, batch):
    output = subprocess.check_output([sys.executable, "-B", path, str(batch)], timeout=600)
    run = json.loads(output)
    return dict(
        step_summary([run]),
        sha256=run["sha256"],
        system_page_events=run["system_page_events"],
        cases=run["cases"],
        answers_per_second=round(run["cases"] * (STEPS - 1) * 1e9 / run["elapsed_ns"], 2),
        batch=batch,
    )


def compare(
    ident, path, adapter, bundle, select, method, *, install=None, batch=100, subset=None, large=None
):
    if sys.argv[1:]:
        print(json.dumps(trial(int(sys.argv[1]), adapter, bundle, select, install, subset)))
        return
    if large is None:
        large = adapter.COUNT
    before, after = measure(path, batch), measure(path, large)
    count = before["cases"]
    save(
        ident,
        path,
        before,
        after,
        [
            {
                "name": "Every ordered verdict matched",
                "detail": f"All {STEPS * count} answers per mode checked individually, including the cold split. Three rotating masks choose correct or incorrect submissions.",
                "passed": count == after["cases"] and before["sha256"] == after["sha256"],
            }
        ],
        f"Two sequential fresh Python guest sessions. Each step grades {count} answers, including guest invocation, stdin and JSON decoding. First split separate, ten warm splits per process. Batch {batch} then {large}. {method} No model inference. Memory sampled after the final grade, before closing the sandbox. System-wide compression can affect both counters.",
        capability="RL-28",
    )
