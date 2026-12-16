"""Compare three generated properties run in separate guest processes and one batch."""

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

RUNNER = (IMAGES / "guest_pytest.py").read_text()
REPEATS = 5
PROPERTIES = ["n + 0 == n", "(n + 1) - n == 1", "-(-n) == n"]
EXAMPLES = 16


def make_suite(properties):
    src = "from hypothesis import given, settings, strategies as st\n"
    for index, prop in enumerate(properties):
        src += f"""
@settings(max_examples={EXAMPLES})
@given(st.integers(min_value=-30000, max_value=30000))
def test_property_{index}(n):
    assert {prop}
"""
    return src.encode()


def trial(run, batch):
    groups = [PROPERTIES] if batch else [[prop] for prop in PROPERTIES]
    suites = [(make_suite(group), len(group)) for group in groups]
    start = footprint()
    times = []
    digest = hashlib.sha256()
    for _ in range(REPEATS + 1):
        began = perf_counter_ns()
        for suite, count in suites:
            data = json.loads(run(RUNNER, suite))
            if not data["complete"] or data["passed"] != count or data["collected"] != count:
                raise ValueError(data)
            digest.update(b"passed\n" * count)
        times.append(perf_counter_ns() - began)
    row = {
        "setup_ns": 0,
        "start": start,
        "live": footprint(),
        "cold": times[0],
        "warm": times[1:],
        "elapsed_ns": sum(times[1:]),
    }
    return dict(step_summary([row]), sha256=digest.hexdigest())


if __name__ == "__main__":
    begin = perf_counter_ns()
    with python_image("testing", os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"]) as run:
        setup = perf_counter_ns() - begin
        before, after = trial(run, False), trial(run, True)
    expected = hashlib.sha256(b"passed\n" * len(PROPERTIES) * (REPEATS + 1)).hexdigest()
    save(
        "LNG-08",
        __file__,
        before,
        after,
        [
            {
                "name": "Nonempty complete runs",
                "passed": before["sha256"] == after["sha256"] == expected,
                "detail": f"All {len(PROPERTIES) * (REPEATS + 1)} properties must pass in each mode.",
            },
        ],
        f"Compare three fresh pytest runs with one batch of three properties. Provisioning took {setup} ns. "
        f"Request {EXAMPLES} generated examples per property. Each mode runs once then {REPEATS} repeats. "
        "A unit is all three properties. The second path may benefit from cached modules. "
        "Tail percentiles are sample maxima. Host memory after each trial excludes short-lived guest peaks. "
        "Compression is not measured. Set WASMER_TEST_FILES and WASMER_RL_WHEELS as in the image guide.",
    )
