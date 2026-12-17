"""Compare checking two prefixes with grading the same complete tau-bench transcript once."""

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
import tau_adapter as tau
from wasix_image import python_image

STEPS = 6


def trial(mode):
    cache = Path(os.environ["UNIFIED_TASK_CACHE"])
    previous, start = pressure(), footprint()
    t = perf_counter_ns()
    digest = hashlib.sha256()
    times = []
    with python_image(tau.BUNDLE, os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"]) as execute:
        tau.install(execute, cache)
        setup = perf_counter_ns() - t
        for i in range(STEPS):
            actions = [
                {"name": "calculate", "kwargs": {"expression": f"{i} + 4"}},
                {"name": "respond", "kwargs": {"content": "Done."}, "reply": "###STOP###"},
            ]
            job = tau.request("retail", 0, actions)
            t = perf_counter_ns()
            if mode == "prefix":
                (partial,) = tau.run(execute, [tau.request("retail", 0, actions[:1])])
                if partial != {"observations": [str(float(i + 4))], "done": False, "reward": None}:
                    raise RuntimeError("unexpected prefix")
            (complete,) = tau.run(execute, [job])
            times.append(perf_counter_ns() - t)
            if complete != {"observations": [str(float(i + 4)), "###STOP###"], "done": True, "reward": 0.0}:
                raise RuntimeError("retail task requires a database change")
            digest.update(json.dumps(complete, sort_keys=True).encode())
        live = footprint()
    return {
        "start": start,
        "live": live,
        "setup_ns": setup,
        "cold": times[0],
        "warm": times[1:],
        "elapsed_ns": sum(times[1:]),
        "sha256": digest.hexdigest(),
        "system_page_events": {k: v - previous[k] for k, v in pressure().items()},
    }


def measure(mode):
    run = json.loads(subprocess.check_output([sys.executable, "-B", __file__, mode], timeout=1200))
    return dict(step_summary([run]), sha256=run["sha256"], system_page_events=run["system_page_events"])


if __name__ == "__main__":
    if sys.argv[1:]:
        print(json.dumps(trial(sys.argv[1])))
    else:
        before, after = measure("prefix"), measure("complete")
        save(
            "RL-28d",
            __file__,
            before,
            after,
            [
                {
                    "name": "Ordered tool results, stops and final rewards",
                    "detail": f"Each run checks {STEPS} transcripts. No exchange was submitted so the required database change is absent and the official reward must be zero.",
                    "passed": before["sha256"] == after["sha256"],
                }
            ],
            "Two sequential isolated guests. For the first retail task the simulator supplies a stop after the agent uses the calculator and responds. Compare consuming that transcript one action at a time with a single full replay. Includes guest startup per invocation, database loading and both hashes at termination. One cold, five warm samples per process. No model requests. Memory is sampled before closing the last guest. System compression may skew these figures.",
            capability="RL-28",
        )
