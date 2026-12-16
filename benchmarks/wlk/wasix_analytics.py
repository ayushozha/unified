"""Measure two aggregation paths inside the same Python build."""

import json

from measure import save
from wasix_trials import IMAGES, image, trial

COUNT = 33
ROWS = 512
GROUPS = 8
GUEST = (IMAGES / "guest_analytics.py").read_text().split('if __name__ == "__main__":')[0]
LOOP = """
from time import perf_counter_ns
n, width, keys = json.load(sys.stdin)
data = frame([[str(j % keys), None if j % 7 == 0 else j - 13] for j in range(width)])
with connect() as db:
    times, result = [], []
    for i in range(n):
        data.loc[0, "amount"] = i
        start = perf_counter_ns()
        result.append(aggregate_database(db, data) if sql else aggregate_frame(data))
        times.append(perf_counter_ns() - start)
print(json.dumps([times, result]))
"""


def expected(i):
    groups = {str(k): [] for k in range(GROUPS)}
    for j in range(ROWS):
        if j == 0 or j % 7:
            groups[str(j % GROUPS)].append(i if j == 0 else j - 13)
    return [[k, len(values), sum(values)] for k, values in sorted(groups.items())]


if __name__ == "__main__":
    payload = json.dumps([COUNT, ROWS, GROUPS]).encode()
    reference = [expected(i) for i in range(COUNT)]
    with image("analytics", timeout_ms=240_000) as run:
        before = trial(run, GUEST + "\nsql = False\n" + LOOP, payload, reference)
        after = trial(run, GUEST + "\nsql = True\n" + LOOP, payload, reference)
    save(
        "LNG-03",
        __file__,
        before,
        after,
        [
            {
                "name": "Grouped count and sum",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"Verified {GROUPS * COUNT} aggregate rows per engine with an independent Python loop.",
            }
        ],
        f"Each of the {COUNT} queries reads {ROWS} rows across {GROUPS} keys. One value changes before each "
        "sample. Time pandas grouping or DuckDB registration, SQL, fetch and cleanup. Use one DuckDB thread. "
        "Two guest processes use the same prepared WASMER_RL_WHEELS and WASMER_TEST_FILES. "
        "Exclude interpreter startup, imports and data creation from warm timings. "
        "The host process retains caches and observations after guest exit. No peak or compression measurement.",
    )
