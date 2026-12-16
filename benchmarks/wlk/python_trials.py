"""Measure two public Python API paths in separate, sequential processes."""

import hashlib
import json
from pathlib import Path
import subprocess
import sys
from time import perf_counter_ns

from measure import save, step_summary
from python_world import footprint


def compare(ident, script, setup, count, expected, method):
    """setup(candidate) returns a function mapping a step index to verified bytes."""
    if len(sys.argv) == 2:
        candidate = sys.argv[1] == "candidate"
        start = footprint()
        begin = perf_counter_ns()
        step = setup(candidate)
        setup_ns = perf_counter_ns() - begin
        digest = hashlib.sha256()
        times = []
        begin = perf_counter_ns()
        for i in range(count):
            op = perf_counter_ns()
            result = step(i)
            times.append(perf_counter_ns() - op)
            digest.update(result)
        elapsed = perf_counter_ns() - begin
        print(json.dumps(dict(cold=times[0], warm=times[1:], elapsed_ns=elapsed,
                              start=start, live=footprint(), setup_ns=setup_ns,
                              candidate=candidate, sha256=digest.hexdigest())))
        return

    def measure(candidate):
        mode = "candidate" if candidate else "baseline"
        command = [sys.executable, str(Path(script).resolve()), mode]
        rows = [json.loads(subprocess.check_output(command, text=True, timeout=180)) for _ in range(5)]
        if any(r["candidate"] != candidate or len(r["warm"]) + 1 != count or
               min(*r["start"], *r["live"], r["elapsed_ns"]) <= 0 for r in rows):
            raise ValueError("incomplete trial")
        return dict(step_summary(rows), sha256=sorted({r["sha256"] for r in rows}))

    before, after = measure(False), measure(True)
    digest = hashlib.sha256(expected).hexdigest()
    save(ident, script, before, after, [
        {"name": "Ordered result bytes", "passed": before["sha256"] == after["sha256"] == [digest],
         "detail": f"Each of ten fresh processes must match the independent SHA-256 {digest}."},
    ], method + f" Five processes per mode, {count} operations per process. Python "
       f"{sys.version.split()[0]}, local wheel. Setup is separate. The first step is cold. "
       "Timing includes result encoding and verification. Throughput also includes hashing. "
       "Process counters include the interpreter and runtime. Compression is not tracked.")
