"""Measure identical three-answer workloads with individual and batched interpreters."""

import hashlib
import json
import os
import sys
from time import perf_counter_ns

from measure import ROOT, save, step_summary
from python_world import footprint

IMAGES = ROOT / "vendor/wasmer-next/lib/sdk/rl-python/images"
sys.path.insert(0, str(IMAGES))
from wasix_image import python_image

GRADER = (IMAGES / "grade_math.py").read_text()
CASES = [
    {"reference": "(x+5)**2", "answer": "x*x+10*x+25"},
    {"reference": "x/3", "answer": "x/4"},
    {"reference": "1", "answer": "1/0"},
]
EXPECTED = [
    {"status": "graded", "reward": 1},
    {"status": "graded", "reward": 0},
    {"status": "invalid_answer", "reward": 0},
]
COUNT = 5


def trial(run, batch):
    start = footprint()
    groups = [CASES] if batch else [[row] for row in CASES]
    times = []
    digest = hashlib.sha256()
    for _ in range(COUNT + 1):
        begin = perf_counter_ns()
        answers = []
        for rows in groups:
            answers.extend(json.loads(run(GRADER, json.dumps(rows).encode())))
        times.append(perf_counter_ns() - begin)
        if answers != EXPECTED:
            raise ValueError("unexpected grade")
        digest.update(json.dumps(answers, sort_keys=True).encode())
    row = {
        "start": start,
        "live": footprint(),
        "setup_ns": 0,
        "cold": times[0],
        "warm": times[1:],
        "elapsed_ns": sum(times[1:]),
    }
    return dict(step_summary([row]), sha256=digest.hexdigest())


if __name__ == "__main__":
    started = perf_counter_ns()
    with python_image("math", os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"]) as run:
        setup = perf_counter_ns() - started
        before = trial(run, False)
        after = trial(run, True)
    save(
        "LNG-07",
        __file__,
        before,
        after,
        [
            {
                "name": "Exact grades",
                "passed": before["sha256"] == after["sha256"],
                "detail": "Every group must return one correct, one wrong and one invalid answer in order.",
            },
        ],
        f"Stock WASIX Python with verified wheels. Initial provisioning took {setup} ns. "
        "One operation grades three answers. Compare three interpreter starts with one import per batch. "
        f"Run once then repeat {COUNT} times per mode. Tiny sample, so tail percentiles are maxima. "
        "Retained workspace and module caches may favor the second condition. Compression is not tracked. "
        "Set WASMER_TEST_FILES and WASMER_RL_WHEELS as in the image guide.",
    )
