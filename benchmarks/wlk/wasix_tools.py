"""Use the same FastAPI jobs and SQL writes with per-item or grouped transactions."""

import json
import os

from measure import save
from wasix_trials import IMAGES, trial

COUNT, WIDTH = 17, 4
GUEST = (IMAGES / "guest_tools.py").read_text().split('if __name__ == "__main__":')[0]
LOOP = """
from time import perf_counter_ns
import sys

async def measure():
    times, answers = [], []
    for jobs in json.load(sys.stdin):
        start = perf_counter_ns()
        if grouped:
            count = await process(jobs)
        else:
            for job in jobs:
                count = await process([job])
        times.append(perf_counter_ns() - start)
        with closing(sqlite3.connect("totals.db")) as db:
            rows = db.execute("SELECT label,total FROM results WHERE rowid > ? ORDER BY rowid",(count-len(jobs),)).fetchall()
        answers.append([count,rows])
    print(json.dumps([times,answers]))

asyncio.run(measure())
"""


def measure(grouped, payload, expected):
    from wasix_image import agent_image

    with agent_image(os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"]) as (guest, run):
        source = (IMAGES / "guest_web.py").read_bytes()
        result = guest.exec("dash", "-ec", "cat > guest_web.py", stdin=source)
        if result["code"] or result["reason"] != "exited" or result["stderr"]:
            raise ValueError("could not prepare application")
        return trial(run, GUEST + f"\ngrouped = {grouped}\n" + LOOP, payload, expected)


if __name__ == "__main__":
    jobs = [[{"label": f"{n}/{i}", "values": [n, -i]} for i in range(WIDTH)] for n in range(COUNT)]
    expected = [[(n + 1) * WIDTH, [[f"{n}/{i}", n - i] for i in range(WIDTH)]] for n in range(COUNT)]
    payload = json.dumps(jobs).encode()
    before, after = [measure(grouped, payload, expected) for grouped in (False, True)]
    save(
        "AGT-07",
        __file__,
        before,
        after,
        [
            {
                "name": "Persisted API responses",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"Verified every label, total and cumulative count for {COUNT * WIDTH} jobs per mode.",
            }
        ],
        f"Each step executes {WIDTH} jobs in one guest. Use separate sessions and transactions per job, "
        "then one session and transaction per group. Both paths load the same ASGI app from a file staged "
        "through dash. Exclude file staging, checking saved rows and the first step from warm timings. "
        "Two independent sandboxes run in one host process. Host memory includes compiled caches. "
        "Peak usage and compression are unmeasured.",
    )
