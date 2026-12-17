"""Compare the same Python feeds on WASIX, the compiled tier and Pydantic Monty."""

import hashlib
import itertools
import json
import os
import statistics
import subprocess
import sys
from importlib.metadata import version
from pathlib import Path
from time import perf_counter_ns as clock

from measure import distribution, save
from python_world import footprint

BACKENDS = ("wasix", "compiled", "monty")
ITERATIONS = 8
CALL = "advance(1, by=2)"
MATH = """s = 0
for i in range(1, 20000):
    s += (i * i) % 997
s"""
SUM = sum(i * i % 997 for i in range(1, 20000))
TASKS = (
    ("add", "1 + 2", 3),
    ("call", CALL, 3),
    ("math", MATH, SUM),
    ("math_call", MATH[:-1] + "advance(s, by=2)", SUM + 2),
)


def run(backend):
    if backend == "wasix":
        from wasmer_rl.monty import Monty
    elif backend == "compiled":
        from wasmer_rl.compiled import Monty
    else:
        from pydantic_monty import Monty

    calls = []

    def advance(x, *, by):
        calls.append((x, by))
        return x + by

    opts = {"skip_type_check": True} if backend == "monty" else {}
    pool_opts = {"min_processes": 1, "max_processes": 1, "pre_warm": 1} if backend == "monty" else {}
    timings = {k: [] for k, _, _ in TASKS}
    answers = []
    start = footprint()
    enter = clock()
    with Monty(**pool_opts) as pool, pool.checkout() as session:
        setup = clock() - enter
        for _ in range(ITERATIONS):
            for name, code, expected in TASKS:
                kwargs = opts | ({"external_lookup": {"advance": advance}} if "call" in name else {})
                before = clock()
                answer = session.feed_run(code, **kwargs)
                timings[name].append(clock() - before)
                if type(answer) is not int or answer != expected:
                    raise ValueError((name, answer, expected))
                answers.append(answer)
        live = footprint()
        if backend == "compiled" and session.backend != "wasm":
            raise ValueError("unexpected fallback")
        stop = clock()
    close = clock() - stop
    if calls != [(1, 2), (SUM, 2)] * ITERATIONS:
        raise ValueError("callback ordering")
    digest = hashlib.sha256(json.dumps([answers, calls]).encode()).hexdigest()
    return {
        "backend": backend,
        "setup": setup,
        "close": close,
        "start": start,
        "live": live,
        "timings": timings,
        "digest": digest,
    }


def metrics(rows):
    values = [v for row in rows for series in row["timings"].values() for v in series[1:]]
    return {
        "setup_ns": distribution(r["setup"] for r in rows),
        "close_ns": distribution(r["close"] for r in rows),
        "first_ns": {k: distribution(r["timings"][k][0] for r in rows) for k, _, _ in TASKS},
        "warm_ns": {k: distribution(v for r in rows for v in r["timings"][k][1:]) for k, _, _ in TASKS},
        "warm_feeds_per_second": round(len(values) * 1e9 / sum(values), 2),
        "host_process_median_bytes": {
            k: dict(
                zip(
                    ("physical", "rss"),
                    map(statistics.median, zip(*(r[k] for r in rows), strict=True)),
                    strict=True,
                )
            )
            for k in ("start", "live")
        },
        "sha256": rows[0]["digest"],
    }


def main():
    if version("pydantic-monty") != "1.7.0":
        raise ValueError("requires pydantic-monty==1.7.0")
    runs = []
    for order in itertools.permutations(BACKENDS):
        for backend in order:
            raw = subprocess.check_output([sys.executable, __file__, backend], text=True, timeout=90)
            runs.append(json.loads(raw))
    if path := os.getenv("UNIFIED_RAW"):
        Path(path).write_text(json.dumps(runs, indent=2) + "\n")
    unique = {r["digest"] for r in runs}
    before, after, reference = (metrics([r for r in runs if r["backend"] == key]) for key in BACKENDS)
    after["pydantic_monty_1_7"] = reference
    for label, row in zip(BACKENDS, (before, after, reference), strict=True):
        print(label, {key: val["p50"] for key, val in row["warm_ns"].items()})
    save(
        "INT-02a",
        __file__,
        before,
        after,
        [
            {
                "name": "Identical results and ordered host arguments",
                "passed": len(unique) == 1,
                "detail": f"{len(runs)} new processes, {ITERATIONS * len(TASKS)} feeds each. Verified every integer and both calls in each cycle.",
            }
        ],
        "Install the release SDK and pydantic-monty==1.7.0, put its worker on PATH and set WASMER_TEST_FILES. "
        "Run the six execution orders sequentially. Time pool plus checkout separately. The first call per workload includes compilation. "
        "The remaining seven per process include validation, Python feed and result delivery. Monty uses skip_type_check as in the earlier comparison. "
        "Throughput excludes setup and close. Both memory counters cover only the host process, excluding the separate Monty worker. "
        "These four shared-source cases are distinct from upstream Criterion. This check measures output parity, not a universal lead.",
        capability=["INT-02", "RT-01"],
    )


if __name__ == "__main__":
    if len(sys.argv) == 2 and sys.argv[1] in BACKENDS:
        print(json.dumps(run(sys.argv[1])))
    else:
        main()
