"""Compare two local test transports with adapters for the guest byte interface."""

import json

from measure import save
from wasix_trials import IMAGES, image, trial

COUNT = 65
APPS = "".join((IMAGES / name).read_text() for name in ("guest_bridge.py", "bridge_apps.py"))
COMMON = """
import asyncio, httpx, json
from time import perf_counter_ns

values = [bytes.fromhex(v) for v in json.load(sys.stdin)]
times, results = [], []
"""
HTTPX = """
async def compare():
    params = dict(base_url="http://guest", trust_env=False, headers={"content-type": MIME})
    with httpx.Client(transport=httpx.WSGITransport(app=flask), **params) as sync:
        async with httpx.AsyncClient(transport=httpx.ASGITransport(app=fast), **params) as client:
            for body in values:
                start = perf_counter_ns()
                a = await client.post("/echo", content=body)
                b = sync.post("/echo", content=body)
                pair = [r.status_code.to_bytes(2, "big") + r.content for r in (a, b)]
                times.append(perf_counter_ns() - start)
                results.append([part.hex() for part in pair])

asyncio.run(compare())
"""
ADAPTER = """
call_fast = asgi_post(fast, "/echo")
call_flask = wsgi_post(flask, "/echo")
for body in values:
    start = perf_counter_ns()
    pair = [call_fast(body), call_flask(body)]
    times.append(perf_counter_ns() - start)
    results.append([part.hex() for part in pair])
"""


if __name__ == "__main__":
    bodies = [(bytes([i, 255, 0]) * 8).hex() for i in range(COUNT)]
    payload = json.dumps(bodies).encode()
    expected = [["00c9" + data] * 2 for data in bodies]
    with image("bridge") as run:
        before, after = [
            trial(run, APPS + COMMON + program + "\nprint(json.dumps([times, results]))", payload, expected)
            for program in (HTTPX, ADAPTER)
        ]
    save(
        "LNG-21a",
        __file__,
        before,
        after,
        [
            {
                "name": "Status and binary body",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"Compared {COUNT} FastAPI and Flask pairs per mode against 201 and exact input bytes.",
            }
        ],
        "Run one FastAPI and one Flask POST in each timed pair, with the same binary inputs in WASIX Python. "
        "Use HTTPX ASGITransport and WSGITransport as the reference. The candidate passes bytes to each "
        "bound handler directly. Exclude setup, app imports and result hashing. Sample host process memory "
        "after each interpreter exits. Peak memory and compression are unmeasured. These are two-route "
        "in-guest timings. This test does not measure a native host crossing.",
        capability="LNG-21",
    )
