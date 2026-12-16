"""Time matching HTTPX requests through the Starlette and FastAPI routers in WASIX."""

import json

from measure import save
from wasix_trials import IMAGES, image, trial

COUNT = 65
GUEST = (IMAGES / "guest_web.py").read_text().split('if __name__ == "__main__":')[0]
LOOP = """
from time import perf_counter_ns

async def measure():
    times, answers = [], []
    async with client(app) as session:
        for job in json.load(sys.stdin):
            start = perf_counter_ns()
            response = await session.post("/total", json=job)
            answers.append([response.status_code, response.json()])
            times.append(perf_counter_ns() - start)
    print(json.dumps([times, answers]))

asyncio.run(measure())
"""


if __name__ == "__main__":
    requests = [{"label": f"row-{n}", "values": [n, -3, n]} for n in range(COUNT)]
    expected = [[200, {"label": f"row-{n}", "total": 2 * n - 3}] for n in range(COUNT)]
    payload = json.dumps(requests).encode()
    with image("web") as run:
        before = trial(run, GUEST + "\napp = star\n" + LOOP, payload, expected)
        after = trial(run, GUEST + "\napp = fast\n" + LOOP, payload, expected)
    save(
        "LNG-09",
        __file__,
        before,
        after,
        [
            {
                "name": "HTTP status and response body",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"Checked each of {COUNT} results per framework with a separate arithmetic reference.",
            }
        ],
        f"Send {COUNT} POST requests per interpreter using the same HTTPX ASGI transport and strict schema. "
        "Starlette calls the validator directly. FastAPI performs validation during routing. "
        "Include request construction and decoding the response. Exclude imports and interpreter startup. "
        "Host memory sampled after guest exit includes caches. Peak memory and compression are unmeasured. "
        "This measures in-guest HTTP handling and excludes host shared-memory transport.",
    )
